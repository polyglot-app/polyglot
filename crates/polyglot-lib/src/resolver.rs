//! Reference resolution and target-compatibility lowering for message patterns.

use crate::config::TargetFormat;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::ir::{
    LocaleResource, MatchVariant, Pattern, PatternElement, SelectVariant, SpanInfo,
    is_bidi_isolate_char, strip_bidi_isolate_chars,
};
use std::collections::HashSet;

/// Context passed when resolving message/term references and checking target compatibility.
pub struct ResolveContext<'a> {
    /// Locale resource used to resolve message and term references.
    pub resource: &'a LocaleResource,
    /// Identifier of the target currently being compiled.
    pub target_id: &'a str,
    /// Output format of the target currently being compiled.
    pub target_format: TargetFormat,
    /// Locale tag of the resource being resolved.
    pub locale: &'a str,
    /// Identifier of the message currently being resolved.
    pub message_id: &'a str,
    /// Source span of the message currently being resolved.
    pub span: &'a SpanInfo,
    /// Collector for compiler warnings emitted during resolution.
    pub diagnostics: &'a mut Vec<CompilerDiagnostic>,
}

impl<'a> ResolveContext<'a> {
    /// Emits a warning attached to the current target, locale, message, and source span.
    pub fn warn(&mut self, code: WarningCode, msg: impl Into<String>) {
        self.diagnostics.push(
            CompilerDiagnostic::warning(code, msg)
                .with_target(self.target_id, self.target_format)
                .with_locale(self.locale)
                .with_message_id(self.message_id)
                .with_span(self.span),
        );
    }

    /// Emits a warning with an optional related span and help note.
    pub fn warn_with_details(
        &mut self,
        code: WarningCode,
        msg: impl Into<String>,
        related: Option<(&str, SpanInfo)>,
        help: Option<&str>,
    ) {
        let mut diag = CompilerDiagnostic::warning(code, msg)
            .with_target(self.target_id, self.target_format)
            .with_locale(self.locale)
            .with_message_id(self.message_id)
            .with_span(self.span);
        if let Some((label, span)) = related {
            diag = diag.with_related(label, span);
        }
        if let Some(help) = help {
            diag = diag.with_help(help);
        }
        self.diagnostics.push(diag);
    }
}

/// Resolves message and term references into inline patterns for non-Fluent targets,
/// emitting compiler warnings for unsupported or lossy IR features.
pub fn resolve_pattern_for_target(pattern: &Pattern, ctx: &mut ResolveContext<'_>) -> Pattern {
    let mut visited = HashSet::new();
    visited.insert(format!("msg:{}", ctx.message_id));
    resolve_pattern_inner(pattern, ctx, &mut visited)
}

fn resolve_pattern_inner(
    pattern: &Pattern,
    ctx: &mut ResolveContext<'_>,
    visited: &mut HashSet<String>,
) -> Pattern {
    let mut out = Vec::with_capacity(pattern.elements.len());
    let mut warned_bidi = false;
    let mut warned_markup = false;

    for el in &pattern.elements {
        match el {
            PatternElement::Text(text) => {
                if !ctx.target_format.is_native_fluent() && text.chars().any(is_bidi_isolate_char) {
                    if !warned_bidi {
                        ctx.warn(
                            WarningCode::UnsupportedBidiIsolation,
                            format!(
                                "BiDi isolation marks are not supported by {}; stripping explicit isolate characters",
                                ctx.target_format.display_name()
                            ),
                        );
                        warned_bidi = true;
                    }
                    out.push(PatternElement::Text(strip_bidi_isolate_chars(text)));
                } else {
                    out.push(PatternElement::Text(text.clone()));
                }
            }
            PatternElement::MessageRef { id, attribute } => {
                let visit_key = match attribute {
                    Some(attr) => format!("msg:{id}.{attr}"),
                    None => format!("msg:{id}"),
                };
                if !visited.insert(visit_key.clone()) {
                    let related = ctx
                        .resource
                        .messages
                        .get(id)
                        .filter(|m| &m.span != ctx.span)
                        .map(|m| ("cycle involves definition here", m.span.clone()));
                    ctx.warn_with_details(
                        WarningCode::CyclicReference,
                        format!("cyclic message reference to '{visit_key}'"),
                        related,
                        Some("break the cycle so messages do not reference each other recursively"),
                    );
                    out.push(PatternElement::Text(format!("{{{id}}}")));
                    continue;
                }

                let referenced = ctx.resource.messages.get(id).and_then(|m| match attribute {
                    Some(attr) => m.attributes.get(attr),
                    None => m.value.as_ref(),
                });

                if let Some(target_pat) = referenced {
                    let resolved = resolve_pattern_inner(target_pat, ctx, visited);
                    out.extend(resolved.elements);
                } else {
                    ctx.warn_with_details(
                        WarningCode::UnresolvedMessageReference,
                        format!(
                            "unresolved message reference '{}' in locale '{}'",
                            match attribute {
                                Some(a) => format!("{id}.{a}"),
                                None => id.clone(),
                            },
                            ctx.locale
                        ),
                        None,
                        Some("define the referenced message in this locale or fix the reference identifier"),
                    );
                    out.push(PatternElement::Text(format!("{{{id}}}")));
                }
                visited.remove(&visit_key);
            }
            PatternElement::TermRef {
                id,
                attribute,
                named_args,
            } => {
                if !named_args.is_empty() && !ctx.target_format.is_native_fluent() {
                    ctx.warn(
                        WarningCode::ParameterizedTermReference,
                        format!(
                            "parameterized term reference '-{id}' cannot be evaluated dynamically in {}; using default term value",
                            ctx.target_format.display_name()
                        ),
                    );
                }

                let visit_key = match attribute {
                    Some(attr) => format!("term:{id}.{attr}"),
                    None => format!("term:{id}"),
                };
                if !visited.insert(visit_key.clone()) {
                    let related = ctx
                        .resource
                        .terms
                        .get(id)
                        .filter(|t| &t.span != ctx.span)
                        .map(|t| ("cycle involves term definition here", t.span.clone()));
                    ctx.warn_with_details(
                        WarningCode::CyclicReference,
                        format!("cyclic term reference to '-{id}'"),
                        related,
                        Some("break the cycle so terms do not reference each other recursively"),
                    );
                    out.push(PatternElement::Text(format!("{{-{id}}}")));
                    continue;
                }

                let referenced = ctx.resource.terms.get(id).and_then(|t| match attribute {
                    Some(attr) => t.attributes.get(attr),
                    None => Some(&t.value),
                });

                if let Some(term_pat) = referenced {
                    let resolved = resolve_pattern_inner(term_pat, ctx, visited);
                    out.extend(resolved.elements);
                } else {
                    ctx.warn_with_details(
                        WarningCode::UnresolvedTermReference,
                        format!("unresolved term reference '-{id}'"),
                        None,
                        Some("define the '-term' in this locale or fix the term reference"),
                    );
                    out.push(PatternElement::Text(format!("{{-{id}}}")));
                }
                visited.remove(&visit_key);
            }
            PatternElement::Select { selector, variants } => {
                let resolved_variants = variants
                    .iter()
                    .map(|v| SelectVariant {
                        key: v.key.clone(),
                        is_default: v.is_default,
                        pattern: resolve_pattern_inner(&v.pattern, ctx, visited),
                    })
                    .collect();
                out.push(PatternElement::Select {
                    selector: selector.clone(),
                    variants: resolved_variants,
                });
            }
            PatternElement::MultiSelect {
                selectors,
                variants,
            } => {
                let resolved_variants = variants
                    .iter()
                    .map(|v| MatchVariant {
                        keys: v.keys.clone(),
                        is_default: v.is_default,
                        pattern: resolve_pattern_inner(&v.pattern, ctx, visited),
                    })
                    .collect();
                out.push(PatternElement::MultiSelect {
                    selectors: selectors.clone(),
                    variants: resolved_variants,
                });
            }
            PatternElement::Markup {
                name,
                kind,
                options,
            } => {
                if !ctx.target_format.supports_inline_markup() {
                    if !warned_markup {
                        ctx.warn(
                            WarningCode::UnsupportedMarkup,
                            format!(
                                "inline MF2 markup '{{#{name}}}' is not supported by {}; stripping markup tags",
                                ctx.target_format.display_name()
                            ),
                        );
                        warned_markup = true;
                    }
                } else {
                    out.push(PatternElement::Markup {
                        name: name.clone(),
                        kind: *kind,
                        options: options.clone(),
                    });
                }
            }
            other => out.push(other.clone()),
        }
    }

    merge_adjacent_text(Pattern { elements: out })
}

fn merge_adjacent_text(pattern: Pattern) -> Pattern {
    let mut merged: Vec<PatternElement> = Vec::with_capacity(pattern.elements.len());
    for el in pattern.elements {
        match (merged.last_mut(), el) {
            (Some(PatternElement::Text(prev)), PatternElement::Text(next)) => {
                prev.push_str(&next);
            }
            (_, other) => merged.push(other),
        }
    }
    Pattern { elements: merged }
}
