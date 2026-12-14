use crate::config::SourceFormat;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::ir::{
    InlineExpr, LocaleResource, MarkupKind, MatchVariant, MessageEntry, Pattern, PatternElement,
    SelectVariant, SpanInfo, VariantKey, canonical_function_name,
};
use crate::parser::{ParsedSourceFile, SourceParser};
use indexmap::IndexMap;
use mf2_model::{
    Declaration, ErrorClass, ErrorKind, Expression, FunctionRef, Key, Message, OptionValue,
    Options, PatternPart,
};
use mf2_syntax::Parser as Mf2Parser;
use std::collections::HashSet;
use std::path::Path;
use unic_langid::LanguageIdentifier;

/// Frontend parser for Fluent-style `.mf2` resource files backed by `mf2-syntax` and `mf2-model`.
pub struct IcuMf2SourceParser;

impl SourceParser for IcuMf2SourceParser {
    fn format(&self) -> SourceFormat {
        SourceFormat::IcuV2
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["mf2"]
    }

    fn parse_file(&self, source: &str, file: &Path, locale: &str) -> ParsedSourceFile {
        parse_mf2_resource(source, file, locale)
    }

    fn validate_locale(
        &self,
        locale: &LanguageIdentifier,
        resource: &LocaleResource,
    ) -> Vec<CompilerDiagnostic> {
        let mut diagnostics = Vec::new();
        let mut seen = HashSet::new();

        for (path, raw) in &resource.raw_sources {
            let parsed = parse_mf2_container(raw);
            for raw_entry in parsed.entries {
                if !seen.insert(raw_entry.id.clone()) {
                    diagnostics.push(
                        CompilerDiagnostic::warning(
                            WarningCode::BundleValidation,
                            format!(
                                "duplicate MF2 message '{}' across files in locale '{}'",
                                raw_entry.id, locale
                            ),
                        )
                        .with_locale(locale.to_string())
                        .with_message_id(&raw_entry.id)
                        .with_location(Some(path.clone()), Some(raw_entry.line), Some(1)),
                    );
                }
            }
        }

        diagnostics
    }
}

struct LineSpan {
    body_byte_start: usize,
    body_byte_end: usize,
    file_line: usize,
    file_col: usize,
}

struct RawContainerEntry {
    id: String,
    comment: Option<String>,
    line: usize,
    body: String,
    line_map: Vec<LineSpan>,
}

struct ParsedContainer {
    entries: Vec<RawContainerEntry>,
    resource_comments: Vec<String>,
    diagnostics: Vec<(usize, usize, String)>,
}

/// Parses a Fluent-style `.mf2` file into IR entries using `mf2-syntax`.
pub fn parse_mf2_resource(source: &str, file: &Path, locale: &str) -> ParsedSourceFile {
    let container = parse_mf2_container(source);
    let mut diagnostics = Vec::new();
    let mut messages = IndexMap::new();
    let mut parser = Mf2Parser::new();

    for (line, col, msg) in container.diagnostics {
        diagnostics.push(
            CompilerDiagnostic::error(WarningCode::SyntaxError, msg)
                .with_locale(locale)
                .with_location(Some(file.to_path_buf()), Some(line), Some(col)),
        );
    }

    for entry in container.entries {
        let parsed = parser.parse_model(&entry.body);
        let mut has_blocking_error = false;

        for diag in parsed.diagnostics.iter() {
            let (line, col) = diag
                .span
                .map(|s| map_body_offset(&entry.body, &entry.line_map, s.start as usize, entry.line))
                .unwrap_or((entry.line, 1));
            let code = match diag.kind.class() {
                ErrorClass::Syntax => WarningCode::SyntaxError,
                _ => WarningCode::InvalidDeclaration,
            };
            let description = describe_mf2_diagnostic(diag.kind, diag.code);
            diagnostics.push(
                CompilerDiagnostic::error(
                    code,
                    format!("MF2 error in '{}': {description}", entry.id),
                )
                .with_locale(locale)
                .with_message_id(&entry.id)
                .with_location(Some(file.to_path_buf()), Some(line), Some(col)),
            );
            has_blocking_error = true;
        }

        if let Some(msg_model) = parsed.message {
            let pattern = lower_mf2_message(&msg_model);
            messages.insert(
                entry.id.clone(),
                MessageEntry {
                    id: entry.id,
                    comment: entry.comment,
                    value: Some(pattern),
                    attributes: IndexMap::new(),
                    span: SpanInfo {
                        file: Some(file.to_path_buf()),
                        line: Some(entry.line),
                        column: Some(1),
                    },
                },
            );
        } else if !has_blocking_error {
            diagnostics.push(
                CompilerDiagnostic::error(
                    WarningCode::SyntaxError,
                    format!("MF2 error in '{}': could not parse message body", entry.id),
                )
                .with_locale(locale)
                .with_message_id(&entry.id)
                .with_location(Some(file.to_path_buf()), Some(entry.line), Some(1)),
            );
        }
    }

    ParsedSourceFile {
        messages,
        terms: IndexMap::new(),
        resource_comments: container.resource_comments,
        diagnostics,
    }
}

fn parse_mf2_container(source: &str) -> ParsedContainer {
    let raw_lines: Vec<&str> = source.lines().collect();
    let mut entries = Vec::new();
    let mut resource_comments = Vec::new();
    let mut diagnostics = Vec::new();

    let mut pending_resource_comment: Vec<String> = Vec::new();
    let mut pending_msg_comment: Vec<String> = Vec::new();
    let mut idx = 0usize;

    while idx < raw_lines.len() {
        let line = raw_lines[idx];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            if !pending_resource_comment.is_empty() {
                resource_comments.push(pending_resource_comment.join("\n"));
                pending_resource_comment.clear();
            }
            pending_msg_comment.clear();
            idx += 1;
            continue;
        }

        if !line.starts_with([' ', '\t']) {
            if let Some(rest) = line.strip_prefix("###") {
                pending_msg_comment.clear();
                pending_resource_comment.push(strip_one_leading_space(rest).to_string());
                idx += 1;
                continue;
            }
            if line.starts_with("##") {
                pending_msg_comment.clear();
                idx += 1;
                continue;
            }
            if let Some(rest) = line.strip_prefix('#') {
                if !pending_resource_comment.is_empty() {
                    resource_comments.push(pending_resource_comment.join("\n"));
                    pending_resource_comment.clear();
                }
                pending_msg_comment.push(strip_one_leading_space(rest).to_string());
                idx += 1;
                continue;
            }
        }

        if !pending_resource_comment.is_empty() {
            resource_comments.push(pending_resource_comment.join("\n"));
            pending_resource_comment.clear();
        }

        if let Some((key, inline_rest, inline_col)) = parse_key_line(line) {
            let entry_line = idx + 1;
            let comment = (!pending_msg_comment.is_empty()).then(|| pending_msg_comment.join("\n"));
            pending_msg_comment.clear();

            idx += 1;
            let mut cont_lines: Vec<(usize, &str)> = Vec::new();
            while idx < raw_lines.len() {
                let next_line = raw_lines[idx];
                if next_line.starts_with([' ', '\t']) {
                    cont_lines.push((idx + 1, next_line));
                    idx += 1;
                } else if next_line.trim().is_empty() {
                    // Blank line stays inside the block only if followed by another indented line.
                    let mut look = idx + 1;
                    while look < raw_lines.len() && raw_lines[look].trim().is_empty() {
                        look += 1;
                    }
                    if look < raw_lines.len() && raw_lines[look].starts_with([' ', '\t']) {
                        cont_lines.push((idx + 1, next_line));
                        idx += 1;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }

            let (body, line_map) = assemble_entry_body(entry_line, inline_rest, inline_col, &cont_lines);
            entries.push(RawContainerEntry {
                id: key.to_string(),
                comment,
                line: entry_line,
                body,
                line_map,
            });
        } else {
            pending_msg_comment.clear();
            let col = line
                .char_indices()
                .find(|(_, c)| !c.is_whitespace())
                .map(|(i, _)| line[..i].chars().count() + 1)
                .unwrap_or(1);
            diagnostics.push((
                idx + 1,
                col,
                format!("unparseable .mf2 entry: {trimmed}"),
            ));
            idx += 1;
        }
    }

    if !pending_resource_comment.is_empty() {
        resource_comments.push(pending_resource_comment.join("\n"));
    }

    ParsedContainer {
        entries,
        resource_comments,
        diagnostics,
    }
}

fn strip_one_leading_space(s: &str) -> &str {
    s.strip_prefix(' ').unwrap_or(s)
}

fn parse_key_line(line: &str) -> Option<(&str, &str, usize)> {
    if line.starts_with([' ', '\t']) {
        return None;
    }
    let eq_pos = line.find('=')?;
    let key = line[..eq_pos].trim_end();
    if !is_valid_mf2_resource_key(key) {
        return None;
    }
    let after_eq = &line[eq_pos + 1..];
    let trimmed_after = after_eq.trim_start();
    let leading_ws_chars = after_eq.len() - trimmed_after.len();
    let inline_col = line[..eq_pos + 1].chars().count() + leading_ws_chars + 1;
    Some((key, trimmed_after, inline_col))
}

fn is_valid_mf2_resource_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let valid_first = first.is_ascii_alphabetic() || first == '_';
    valid_first
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !key.ends_with('.')
}

fn assemble_entry_body(
    entry_line: usize,
    inline_rest: &str,
    inline_col: usize,
    cont_lines: &[(usize, &str)],
) -> (String, Vec<LineSpan>) {
    let mut body = String::new();
    let mut line_map = Vec::new();

    // Trim trailing blank continuation lines.
    let end_cont = cont_lines
        .iter()
        .rposition(|(_, l)| !l.trim().is_empty())
        .map(|i| i + 1)
        .unwrap_or(0);
    let cont_lines = &cont_lines[..end_cont];

    let common_indent = cont_lines
        .iter()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(_, l)| l.bytes().take_while(|b| *b == b' ' || *b == b'\t').count())
        .min()
        .unwrap_or(0);

    if !inline_rest.is_empty() || cont_lines.is_empty() {
        let start = body.len();
        body.push_str(inline_rest);
        let end = body.len();
        line_map.push(LineSpan {
            body_byte_start: start,
            body_byte_end: end,
            file_line: entry_line,
            file_col: inline_col,
        });
    }

    for &(file_line, raw_line) in cont_lines {
        if !body.is_empty() {
            body.push('\n');
        }
        let dedented = if raw_line.len() > common_indent && !raw_line.trim().is_empty() {
            &raw_line[common_indent..]
        } else if raw_line.trim().is_empty() {
            ""
        } else {
            raw_line
        };
        let file_col = if raw_line.trim().is_empty() {
            1
        } else {
            raw_line[..common_indent.min(raw_line.len())].chars().count() + 1
        };
        let start = body.len();
        body.push_str(dedented);
        let end = body.len();
        line_map.push(LineSpan {
            body_byte_start: start,
            body_byte_end: end,
            file_line,
            file_col,
        });
    }

    (body, line_map)
}

fn map_body_offset(
    body: &str,
    line_map: &[LineSpan],
    offset: usize,
    fallback_line: usize,
) -> (usize, usize) {
    let clamped = offset.min(body.len());
    for span in line_map {
        if clamped >= span.body_byte_start && clamped <= span.body_byte_end {
            let col_offset = body[span.body_byte_start..clamped].chars().count();
            return (span.file_line, span.file_col + col_offset);
        }
    }
    line_map
        .last()
        .map(|s| {
            let len_chars = body[s.body_byte_start..s.body_byte_end].chars().count();
            (s.file_line, s.file_col + len_chars)
        })
        .unwrap_or((fallback_line, 1))
}

fn lower_mf2_message(message: &Message<'_>) -> Pattern {
    let mut env: IndexMap<String, InlineExpr> = IndexMap::new();
    for decl in message.declarations() {
        match decl {
            Declaration::Input(input) => {
                if let Some(func) = &input.value.function {
                    let expr = lower_function_call(
                        Some(InlineExpr::Variable(input.name.to_string())),
                        func,
                        &env,
                    );
                    env.insert(input.name.to_string(), expr);
                }
            }
            Declaration::Local(local) => {
                let expr = lower_mf2_expression(&local.value, &env);
                env.insert(local.name.to_string(), expr);
            }
            _ => {}
        }
    }

    match message {
        Message::Pattern(pm) => lower_mf2_pattern(&pm.pattern, &env),
        Message::Select(sm) => {
            if sm.selectors.len() <= 1 {
                let selector = sm
                    .selectors
                    .first()
                    .map(|v| resolve_var_expr(&v.name, &env))
                    .unwrap_or_else(|| InlineExpr::Variable("value".to_string()));
                let variants = sm
                    .variants
                    .iter()
                    .map(|v| {
                        let first_key = v.keys.first();
                        let (key, is_default) = match first_key {
                            Some(k) => lower_variant_key(k),
                            None => (VariantKey::Identifier("other".to_string()), true),
                        };
                        SelectVariant {
                            key,
                            is_default,
                            pattern: lower_mf2_pattern(&v.value, &env),
                        }
                    })
                    .collect();
                Pattern {
                    elements: vec![PatternElement::Select { selector, variants }],
                }
            } else {
                let selectors: Vec<InlineExpr> = sm
                    .selectors
                    .iter()
                    .map(|v| resolve_var_expr(&v.name, &env))
                    .collect();
                let variants = sm
                    .variants
                    .iter()
                    .map(|v| {
                        let is_default = v.keys.iter().all(|k| matches!(k, Key::CatchAll(_)));
                        let keys = v
                            .keys
                            .iter()
                            .map(|k| lower_variant_key(k).0)
                            .collect();
                        MatchVariant {
                            keys,
                            is_default,
                            pattern: lower_mf2_pattern(&v.value, &env),
                        }
                    })
                    .collect();
                Pattern {
                    elements: vec![PatternElement::MultiSelect {
                        selectors,
                        variants,
                    }],
                }
            }
        }
        _ => Pattern::default(),
    }
}

fn lower_mf2_pattern(pattern: &mf2_model::Pattern<'_>, env: &IndexMap<String, InlineExpr>) -> Pattern {
    let mut elements = Vec::new();
    for part in pattern.parts() {
        match part {
            PatternPart::Text(text) => elements.push(PatternElement::Text(text.to_string())),
            PatternPart::Expression(expr) => {
                elements.push(inline_to_pattern_element(lower_mf2_expression(expr, env)));
            }
            PatternPart::Markup(markup) => {
                let kind = match markup.kind {
                    mf2_model::MarkupKind::Open => MarkupKind::Open,
                    mf2_model::MarkupKind::Standalone => MarkupKind::Standalone,
                    mf2_model::MarkupKind::Close => MarkupKind::Close,
                };
                elements.push(PatternElement::Markup {
                    name: markup.name.to_string(),
                    kind,
                    options: lower_options(&markup.options, env),
                });
            }
            _ => {}
        }
    }
    Pattern { elements }
}

fn resolve_var_expr(name: &str, env: &IndexMap<String, InlineExpr>) -> InlineExpr {
    env.get(name)
        .cloned()
        .unwrap_or_else(|| InlineExpr::Variable(name.to_string()))
}

fn lower_mf2_expression(
    expr: &Expression<'_>,
    env: &IndexMap<String, InlineExpr>,
) -> InlineExpr {
    match expr {
        Expression::Literal(lit) => {
            let base = if is_numeric_literal(&lit.arg.value) {
                InlineExpr::NumberLiteral(lit.arg.value.to_string())
            } else {
                InlineExpr::StringLiteral(lit.arg.value.to_string())
            };
            match &lit.function {
                Some(func) => lower_function_call(Some(base), func, env),
                None => base,
            }
        }
        Expression::Variable(var) => {
            let resolved = resolve_var_expr(&var.arg.name, env);
            match &var.function {
                Some(func) => lower_function_call(Some(resolved), func, env),
                None => resolved,
            }
        }
        Expression::Function(fn_expr) => lower_function_call(None, &fn_expr.function, env),
        _ => InlineExpr::StringLiteral(String::new()),
    }
}

fn lower_function_call(
    operand: Option<InlineExpr>,
    func: &FunctionRef<'_>,
    env: &IndexMap<String, InlineExpr>,
) -> InlineExpr {
    let name = canonical_function_name(&func.name);
    let positional = match operand {
        Some(InlineExpr::FunctionCall { positional: inner, .. }) => inner,
        Some(other) => vec![other],
        None => Vec::new(),
    };
    InlineExpr::FunctionCall {
        name,
        positional,
        named: lower_options(&func.options, env),
    }
}

fn lower_options(options: &Options<'_>, env: &IndexMap<String, InlineExpr>) -> IndexMap<String, InlineExpr> {
    let mut map = IndexMap::new();
    for (k, val) in options.iter() {
        let expr = match val {
            OptionValue::Literal(lit) => {
                if is_numeric_literal(&lit.value) {
                    InlineExpr::NumberLiteral(lit.value.to_string())
                } else {
                    InlineExpr::StringLiteral(lit.value.to_string())
                }
            }
            OptionValue::Variable(var) => resolve_var_expr(&var.name, env),
            _ => InlineExpr::StringLiteral(String::new()),
        };
        map.insert(k.to_string(), expr);
    }
    map
}

fn inline_to_pattern_element(inline: InlineExpr) -> PatternElement {
    match inline {
        InlineExpr::Variable(v) => PatternElement::Variable(v),
        InlineExpr::StringLiteral(s) => PatternElement::StringLiteral(s),
        InlineExpr::NumberLiteral(n) => PatternElement::NumberLiteral(n),
        InlineExpr::FunctionCall {
            name,
            positional,
            named,
        } => PatternElement::FunctionCall {
            name,
            positional,
            named,
        },
        InlineExpr::MessageRef { id, attribute } => PatternElement::MessageRef { id, attribute },
        InlineExpr::TermRef {
            id,
            attribute,
            named_args,
        } => PatternElement::TermRef {
            id,
            attribute,
            named_args,
        },
    }
}

fn lower_variant_key(key: &Key<'_>) -> (VariantKey, bool) {
    match key {
        Key::Literal(lit) => {
            let s = lit.value.as_ref();
            let vk = if is_numeric_literal(s) {
                VariantKey::Number(s.to_string())
            } else {
                VariantKey::Identifier(s.to_string())
            };
            (vk, false)
        }
        Key::CatchAll(catch_all) => {
            let label = catch_all
                .value
                .as_deref()
                .unwrap_or("other")
                .to_string();
            (VariantKey::Identifier(label), true)
        }
        _ => (VariantKey::Identifier("other".to_string()), true),
    }
}

fn is_numeric_literal(s: &str) -> bool {
    let trimmed = s.strip_prefix('-').unwrap_or(s);
    !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit())
}

fn describe_mf2_diagnostic(kind: ErrorKind, code: u16) -> &'static str {
    match code {
        1 => "U+0000 is not allowed in MF2 source",
        2 => "literal '}' must be escaped as '\\}'",
        3 => "'\\' must escape '\\', '{', '|' or '}'",
        4 => "placeholder is missing closing '}'",
        5 => "empty '{}' placeholder",
        6 => "unexpected character",
        7 => "whitespace required here",
        8 => "identifier expected",
        9 => "'=' expected in option or declaration",
        10 => "option value must be a literal or $variable",
        11 => "attribute value must be a literal",
        12 => "quoted literal is missing closing '|'",
        13 => "unknown declaration keyword (expected .input, .local, or .match)",
        14 => "expression '{...}' expected",
        15 => ".input requires a variable expression {$name ...}",
        16 => ".local requires a variable $name",
        17 => "complex message requires '{{...}}' body or '.match'",
        18 => "unexpected trailing content after complex message body",
        19 => "quoted pattern is missing closing '}}'",
        20 => ".match requires at least one selector $name",
        21 => ".match requires at least one variant",
        22 => "variant requires at least one key",
        23 => "variant requires quoted pattern '{{...}}'",
        24 => "markup is not allowed in declarations",
        25 => "expression requires operand or :function before attributes",
        101 => "variant key count does not match selector count",
        102 => "missing catch-all '*' fallback variant",
        103 => "selector variable is missing a function annotation (.input/.local)",
        104 => "duplicate variable declaration",
        105 => "declaration references itself before initialization",
        106 => "duplicate option name",
        107 => "duplicate variant key combination",
        _ => match kind {
            ErrorKind::Syntax => "syntax error",
            ErrorKind::VariantKeyMismatch => "variant key mismatch",
            ErrorKind::MissingFallbackVariant => "missing fallback variant '*'",
            ErrorKind::MissingSelectorAnnotation => "missing selector annotation",
            ErrorKind::DuplicateDeclaration => "duplicate declaration",
            ErrorKind::DuplicateOptionName => "duplicate option name",
            ErrorKind::DuplicateVariant => "duplicate variant",
            _ => "invalid MF2 message",
        },
    }
}
