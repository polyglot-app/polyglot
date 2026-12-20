use crate::config::SourceFormat;
use crate::diagnostics::{CompilerDiagnostic, Severity, WarningCode};
use crate::ir::{
    InlineExpr, LocaleResource, MessageEntry, Pattern, PatternElement, SelectVariant, SpanInfo,
    TermEntry, VariantKey,
};
use crate::parser::{ParsedSourceFile, SourceParser, byte_offset_to_line_col};
use fluent_bundle::{FluentBundle, FluentResource};
use fluent_syntax::ast;
use fluent_syntax::parser;
use indexmap::IndexMap;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use unic_langid::LanguageIdentifier;

/// Frontend parser for Project Fluent (`.ftl`) source files.
pub struct FluentSourceParser;

impl SourceParser for FluentSourceParser {
    fn format(&self) -> SourceFormat {
        SourceFormat::Fluent
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["ftl"]
    }

    fn parse_file(&self, source: &str, file: &Path, locale: &str) -> ParsedSourceFile {
        parse_ftl(source, file, locale)
    }

    fn validate_locale(
        &self,
        locale: &LanguageIdentifier,
        resource: &LocaleResource,
    ) -> Vec<CompilerDiagnostic> {
        validate_locale_bundle(locale, resource)
    }
}

/// Parses an `.ftl` file using `fluent_syntax::parser::parse` and lowers into Polyglot IR.
pub fn parse_ftl(source: &str, file: &Path, locale: &str) -> ParsedSourceFile {
    // Normalize CRLF/CR to LF before calling `fluent_syntax::parser::parse` so multiline
    // patterns produce identical AST element segmentation and pattern hashes across platforms.
    let normalized: Cow<'_, str> = if source.contains('\r') {
        Cow::Owned(source.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(source)
    };
    let source = normalized.as_ref();

    let mut diagnostics = Vec::new();
    let resource = match parser::parse(source) {
        Ok(res) => res,
        Err((res, errors)) => {
            for err in errors {
                let (line, col) = byte_offset_to_line_col(source, err.pos.start);
                let byte_end = err.pos.end.max(err.pos.start).min(source.len());
                let byte_start = err.pos.start.min(byte_end);
                diagnostics.push(
                    CompilerDiagnostic::error(
                        WarningCode::SyntaxError,
                        format!("Fluent syntax error: {}", err),
                    )
                    .with_locale(locale)
                    .with_location(Some(file.to_path_buf()), Some(line), Some(col))
                    .with_byte_range(byte_start..byte_end)
                    .with_primary_label(err.to_string()),
                );
            }
            res
        }
    };

    let mut messages: IndexMap<String, MessageEntry> = IndexMap::new();
    let mut terms = IndexMap::new();
    let mut resource_comments = Vec::new();
    let mut duplicate_messages = Vec::new();
    let mut next_search_line: HashMap<String, usize> = HashMap::new();

    for entry in resource.body {
        match entry {
            ast::Entry::Message(msg) => {
                let id = msg.id.name.to_string();
                let start_line = next_search_line.get(&id).copied().unwrap_or(0);
                let (line, col, byte_range) = find_entry_location(source, &id, start_line);
                next_search_line.insert(id.clone(), line);
                let span = SpanInfo {
                    file: Some(file.to_path_buf()),
                    line: Some(line),
                    column: Some(col),
                    byte_range,
                };
                let comment = msg.comment.map(|c| c.content.join("\n"));
                let value = msg.value.map(lower_pattern);
                let mut attributes = IndexMap::new();
                for attr in msg.attributes {
                    attributes.insert(attr.id.name.to_string(), lower_pattern(attr.value));
                }
                if let Some(existing) = messages.get(&id) {
                    duplicate_messages.push((id.clone(), existing.span.clone(), span.clone()));
                }
                messages.insert(
                    id.clone(),
                    MessageEntry {
                        id,
                        comment,
                        value,
                        attributes,
                        span,
                    },
                );
            }
            ast::Entry::Term(term) => {
                let id = term.id.name.to_string();
                let term_key = format!("-{id}");
                let start_line = next_search_line.get(&term_key).copied().unwrap_or(0);
                let (line, col, byte_range) = find_entry_location(source, &term_key, start_line);
                next_search_line.insert(term_key, line);
                let span = SpanInfo {
                    file: Some(file.to_path_buf()),
                    line: Some(line),
                    column: Some(col),
                    byte_range,
                };
                let comment = term.comment.map(|c| c.content.join("\n"));
                let value = lower_pattern(term.value);
                let mut attributes = IndexMap::new();
                for attr in term.attributes {
                    attributes.insert(attr.id.name.to_string(), lower_pattern(attr.value));
                }
                terms.insert(
                    id.clone(),
                    TermEntry {
                        id,
                        comment,
                        value,
                        attributes,
                        span,
                    },
                );
            }
            ast::Entry::ResourceComment(comment) => {
                resource_comments.push(comment.content.join("\n"));
            }
            ast::Entry::Comment(_) | ast::Entry::GroupComment(_) => {}
            ast::Entry::Junk { content } => {
                let trimmed = content.trim();
                if !trimmed.is_empty() && !diagnostics.iter().any(|d| d.severity == Severity::Error)
                {
                    let (line, col, byte_range) = match source.find(trimmed) {
                        Some(start) => {
                            let (l, c) = byte_offset_to_line_col(source, start);
                            (Some(l), Some(c), Some(start..start + trimmed.len()))
                        }
                        None => (None, None, None),
                    };
                    let mut diag = CompilerDiagnostic::error(
                        WarningCode::SyntaxError,
                        format!("unparseable Fluent entry: {trimmed}"),
                    )
                    .with_locale(locale)
                    .with_location(Some(file.to_path_buf()), line, col);
                    if let Some(range) = byte_range {
                        diag = diag.with_byte_range(range);
                    }
                    diagnostics.push(diag);
                }
            }
        }
    }

    ParsedSourceFile {
        messages,
        terms,
        resource_comments,
        duplicate_messages,
        diagnostics,
    }
}

/// Validates aggregated locale `.ftl` sources against `fluent_bundle` to catch runtime conflicts
/// (such as duplicate term IDs or non-message bundle errors). Duplicate message IDs are already
/// recorded with exact spans and emitted as errors during catalog assembly.
pub fn validate_locale_bundle(
    locale: &LanguageIdentifier,
    resource: &LocaleResource,
) -> Vec<CompilerDiagnostic> {
    let mut diagnostics = Vec::new();
    let mut bundle = FluentBundle::new(vec![locale.clone()]);
    let recorded_dup_keys: HashSet<&str> = resource
        .duplicate_keys
        .iter()
        .map(|d| d.key.as_str())
        .collect();

    for (path, raw) in &resource.raw_sources {
        let fluent_res = match FluentResource::try_new(raw.clone()) {
            Ok(res) => res,
            Err((res, _errs)) => res,
        };
        if let Err(errors) = bundle.add_resource(fluent_res) {
            for err in errors {
                let is_recorded_msg_override = matches!(
                    &err,
                    fluent_bundle::FluentError::Overriding { kind, id }
                        if format!("{kind:?}") == "Message"
                            && recorded_dup_keys.contains(id.as_str())
                );
                if is_recorded_msg_override {
                    continue;
                }
                diagnostics.push(build_bundle_error_diagnostic(
                    &err, locale, path, raw, resource,
                ));
            }
        }
    }

    diagnostics
}

fn build_bundle_error_diagnostic(
    err: &fluent_bundle::FluentError,
    locale: &LanguageIdentifier,
    path: &Path,
    raw: &str,
    resource: &LocaleResource,
) -> CompilerDiagnostic {
    let fluent_bundle::FluentError::Overriding { id, .. } = err else {
        return CompilerDiagnostic::error(
            WarningCode::BundleValidation,
            format!("Fluent bundle error: {err:?}"),
        )
        .with_locale(locale.to_string())
        .with_location(Some(path.to_path_buf()), None, None);
    };
    let (line, col, byte_range) = find_entry_location(raw, &format!("-{id}"), 0);
    let mut diag = CompilerDiagnostic::error(
        WarningCode::BundleValidation,
        format!("Fluent duplicate entry '{id}' in locale '{locale}': {err:?}"),
    )
    .with_message_id(id.clone())
    .with_locale(locale.to_string())
    .with_location(Some(path.to_path_buf()), Some(line), Some(col));
    if let Some(range) = byte_range {
        diag = diag.with_byte_range(range);
    }
    if let Some(existing) = resource.terms.get(id.as_str()) {
        diag = diag.with_related("first defined here", existing.span.clone());
    }
    diag
}

fn lower_pattern(pattern: ast::Pattern<&str>) -> Pattern {
    let elements = pattern
        .elements
        .into_iter()
        .map(lower_pattern_element)
        .collect();
    Pattern { elements }
}

fn lower_pattern_element(el: ast::PatternElement<&str>) -> PatternElement {
    match el {
        ast::PatternElement::TextElement { value } => PatternElement::Text(value.to_string()),
        ast::PatternElement::Placeable { expression } => lower_expression(expression),
    }
}

fn lower_expression(expr: ast::Expression<&str>) -> PatternElement {
    match expr {
        ast::Expression::Select { selector, variants } => PatternElement::Select {
            selector: lower_inline_expression(selector),
            variants: variants
                .into_iter()
                .map(|v| SelectVariant {
                    key: match v.key {
                        ast::VariantKey::Identifier { name } => {
                            VariantKey::Identifier(name.to_string())
                        }
                        ast::VariantKey::NumberLiteral { value } => {
                            VariantKey::Number(value.to_string())
                        }
                    },
                    is_default: v.default,
                    pattern: lower_pattern(v.value),
                })
                .collect(),
        },
        ast::Expression::Inline(inline) => match lower_inline_expression(inline) {
            InlineExpr::Variable(name) => PatternElement::Variable(name),
            InlineExpr::StringLiteral(v) => PatternElement::StringLiteral(v),
            InlineExpr::NumberLiteral(v) => PatternElement::NumberLiteral(v),
            InlineExpr::FunctionCall {
                name,
                positional,
                named,
            } => PatternElement::FunctionCall {
                name,
                positional,
                named,
            },
            InlineExpr::MessageRef { id, attribute } => {
                PatternElement::MessageRef { id, attribute }
            }
            InlineExpr::TermRef {
                id,
                attribute,
                named_args,
            } => PatternElement::TermRef {
                id,
                attribute,
                named_args,
            },
        },
    }
}

fn lower_inline_expression(inline: ast::InlineExpression<&str>) -> InlineExpr {
    match inline {
        ast::InlineExpression::StringLiteral { value } => {
            InlineExpr::StringLiteral(value.to_string())
        }
        ast::InlineExpression::NumberLiteral { value } => {
            InlineExpr::NumberLiteral(value.to_string())
        }
        ast::InlineExpression::VariableReference { id } => {
            InlineExpr::Variable(id.name.to_string())
        }
        ast::InlineExpression::FunctionReference { id, arguments } => InlineExpr::FunctionCall {
            name: id.name.to_string(),
            positional: arguments
                .positional
                .into_iter()
                .map(lower_inline_expression)
                .collect(),
            named: lower_named_args(arguments.named),
        },
        ast::InlineExpression::MessageReference { id, attribute } => InlineExpr::MessageRef {
            id: id.name.to_string(),
            attribute: attribute.map(|a| a.name.to_string()),
        },
        ast::InlineExpression::TermReference {
            id,
            attribute,
            arguments,
        } => InlineExpr::TermRef {
            id: id.name.to_string(),
            attribute: attribute.map(|a| a.name.to_string()),
            named_args: arguments
                .map(|a| lower_named_args(a.named))
                .unwrap_or_default(),
        },
        ast::InlineExpression::Placeable { expression } => match *expression {
            ast::Expression::Inline(inner) => lower_inline_expression(inner),
            ast::Expression::Select { selector, .. } => lower_inline_expression(selector),
        },
    }
}

fn lower_named_args(named: Vec<ast::NamedArgument<&str>>) -> IndexMap<String, InlineExpr> {
    let mut map = IndexMap::new();
    for arg in named {
        map.insert(
            arg.name.name.to_string(),
            lower_inline_expression(arg.value),
        );
    }
    map
}

fn find_entry_location(
    source: &str,
    prefix_key: &str,
    start_line: usize,
) -> (usize, usize, Option<std::ops::Range<usize>>) {
    let mut line_offset = 0usize;
    for (idx, line) in source.split('\n').enumerate() {
        let trimmed_line = line.strip_suffix('\r').unwrap_or(line);
        if idx >= start_line {
            let trimmed = trimmed_line.trim_start();
            if let Some(rest) = trimmed.strip_prefix(prefix_key)
                && rest.trim_start().starts_with('=')
            {
                let indent_bytes = trimmed_line.len() - trimmed.len();
                let col = trimmed_line[..indent_bytes].chars().count() + 1;
                let start = line_offset + indent_bytes;
                let end = start + prefix_key.len();
                return (idx + 1, col, Some(start..end));
            }
        }
        line_offset += line.len() + 1;
    }
    (1, 1, None)
}
