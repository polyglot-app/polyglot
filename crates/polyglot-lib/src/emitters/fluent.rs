use crate::config::{SourceFormat, TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, TargetCompileResult, default_match_variant, generated_preamble,
};
use crate::ir::{
    InlineExpr, LocaleResource, MessageEntry, Pattern, PatternElement, ProjectCatalog, SpanInfo,
    VariantKey,
};
use indexmap::IndexMap;
use std::collections::HashMap;
use std::path::PathBuf;

/// Emits normalized `.ftl` files per locale.
pub fn emit_fluent(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    let mut files = Vec::new();
    let mut diagnostics = Vec::new();

    for (locale, resource) in &catalog.locales {
        let content = serialize_locale_ftl(
            resource,
            target,
            catalog.source_format != SourceFormat::Fluent,
            &mut diagnostics,
        );
        let rel = PathBuf::from(format!("{locale}.ftl"));
        files.push(CompiledFile {
            relative_path: rel,
            content,
        });
    }

    TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::Fluent,
        files,
        diagnostics,
    }
}

/// Emits typed Rust constants for Fluent message IDs and attributes (`rust_keys.rs`).
pub fn emit_rust_keys(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    let mut diagnostics = Vec::new();
    let mut out = format!(
        "// {}\n\
         #![allow(dead_code)]\n\n",
        generated_preamble()
    );

    if let Some(source_res) = catalog.locales.get(&catalog.source_locale) {
        let mut seen_idents: HashMap<String, (String, crate::ir::SpanInfo)> = HashMap::new();
        let source_locale_str = catalog.source_locale.to_string();

        for msg in source_res.messages.values() {
            if target.include_comments
                && let Some(comment) = &msg.comment
            {
                for line in comment.lines() {
                    out.push_str(&format!("/// {line}\n"));
                }
            }
            let ident = to_rust_const_ident(&msg.id);
            if let Some((prev, prev_span)) =
                seen_idents.insert(ident.clone(), (msg.id.clone(), msg.span.clone()))
            {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::DuplicateRustIdentifier,
                        format!(
                            "message '{}' and '{}' both normalize to Rust identifier '{ident}'",
                            prev, msg.id
                        ),
                    )
                    .with_target(&target.id, TargetFormat::RustKeys)
                    .with_locale(&source_locale_str)
                    .with_message_id(&msg.id)
                    .with_span(&msg.span)
                    .with_related(format!("conflicts with '{prev}' defined here"), prev_span)
                    .with_help(
                        "rename one of the keys so their normalized Rust identifiers are distinct",
                    ),
                );
            }
            out.push_str(&format!("pub const {ident}: &str = \"{}\";\n", msg.id));

            for attr_name in msg.attributes.keys() {
                let attr_key = format!("{}.{attr_name}", msg.id);
                let attr_ident = to_rust_const_ident(&format!("{}_{}", msg.id, attr_name));
                if let Some((prev, prev_span)) =
                    seen_idents.insert(attr_ident.clone(), (attr_key.clone(), msg.span.clone()))
                {
                    diagnostics.push(
                        CompilerDiagnostic::warning(
                            WarningCode::DuplicateRustIdentifier,
                            format!(
                                "attribute '{attr_key}' collides with '{prev}' as '{attr_ident}'"
                            ),
                        )
                        .with_target(&target.id, TargetFormat::RustKeys)
                        .with_locale(&source_locale_str)
                        .with_message_id(&msg.id)
                        .with_span(&msg.span)
                        .with_related(format!("conflicts with '{prev}' defined here"), prev_span)
                        .with_help(
                            "rename the message or attribute to avoid an identifier collision",
                        ),
                    );
                }
                out.push_str(&format!(
                    "pub const {attr_ident}: (&str, &str) = (\"{}\", \"{attr_name}\");\n",
                    msg.id
                ));
            }
        }
    }

    TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::RustKeys,
        files: vec![CompiledFile {
            relative_path: PathBuf::from("rust_keys.rs"),
            content: out,
        }],
        diagnostics,
    }
}

fn to_rust_const_ident(raw: &str) -> String {
    let mut ident = String::with_capacity(raw.len());
    let mut prev_underscore = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            ident.push(ch.to_ascii_uppercase());
            prev_underscore = false;
        } else if !prev_underscore && !ident.is_empty() {
            ident.push('_');
            prev_underscore = true;
        }
    }
    if ident.is_empty() || ident.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        ident.insert_str(0, "KEY_");
    }
    ident
}

pub(crate) fn serialize_locale_ftl(
    resource: &LocaleResource,
    target: &TargetConfig,
    warn_mf2_lossy: bool,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let include_comments = target.include_comments;
    let locale_str = resource.locale.to_string();
    let mut out = format!("### {}\n\n", generated_preamble());
    if include_comments {
        for rc in &resource.resource_comments {
            for line in rc.lines() {
                out.push_str(&format!("### {line}\n"));
            }
            out.push('\n');
        }
    }

    for term in resource.terms.values() {
        if include_comments && let Some(comment) = &term.comment {
            for line in comment.lines() {
                out.push_str(&format!("# {line}\n"));
            }
        }
        out.push_str(&format!(
            "-{} = {}",
            term.id,
            serialize_pattern(
                &term.value,
                target,
                &locale_str,
                &term.id,
                warn_mf2_lossy,
                diagnostics
            )
        ));
        out.push('\n');
        for (attr, pat) in &term.attributes {
            out.push_str(&format!(
                "    .{attr} = {}\n",
                serialize_pattern(
                    pat,
                    target,
                    &locale_str,
                    &term.id,
                    warn_mf2_lossy,
                    diagnostics
                )
            ));
        }
        out.push('\n');
    }

    let grouped_messages = group_messages_for_fluent(resource, warn_mf2_lossy);

    for msg in grouped_messages.values() {
        if include_comments && let Some(comment) = &msg.comment {
            for line in comment.lines() {
                out.push_str(&format!("# {line}\n"));
            }
        }
        if let Some(val) = &msg.value {
            out.push_str(&format!(
                "{} = {}\n",
                msg.id,
                serialize_pattern(
                    val,
                    target,
                    &locale_str,
                    &msg.id,
                    warn_mf2_lossy,
                    diagnostics
                )
            ));
        } else {
            out.push_str(&format!("{} =\n", msg.id));
        }
        for (attr, pat) in &msg.attributes {
            out.push_str(&format!(
                "    .{attr} = {}\n",
                serialize_pattern(
                    pat,
                    target,
                    &locale_str,
                    &msg.id,
                    warn_mf2_lossy,
                    diagnostics
                )
            ));
        }
        out.push('\n');
    }

    out
}

fn group_messages_for_fluent(
    resource: &LocaleResource,
    nest_dotted_keys: bool,
) -> IndexMap<String, MessageEntry> {
    if !nest_dotted_keys {
        return resource.messages.clone();
    }

    let mut grouped: IndexMap<String, MessageEntry> = IndexMap::new();
    for msg in resource.messages.values() {
        if let Some((parent_raw, attr_raw)) = msg.id.split_once('.')
            && !attr_raw.contains('.')
            && is_valid_fluent_ident(parent_raw)
            && is_valid_fluent_ident(attr_raw)
            && let Some(val) = &msg.value
        {
            let entry = grouped
                .entry(parent_raw.to_string())
                .or_insert_with(|| MessageEntry {
                    id: parent_raw.to_string(),
                    comment: None,
                    value: None,
                    attributes: IndexMap::new(),
                    span: SpanInfo::default(),
                });
            entry.attributes.insert(attr_raw.to_string(), val.clone());
            if entry.comment.is_none() {
                entry.comment = msg.comment.clone();
            }
            continue;
        }

        let safe_id = sanitize_fluent_ident(&msg.id);
        grouped.insert(
            safe_id.clone(),
            MessageEntry {
                id: safe_id,
                comment: msg.comment.clone(),
                value: msg.value.clone(),
                attributes: msg.attributes.clone(),
                span: msg.span.clone(),
            },
        );
    }
    grouped
}

fn is_valid_fluent_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn sanitize_fluent_ident(s: &str) -> String {
    if is_valid_fluent_ident(s) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for (ix, ch) in s.chars().enumerate() {
        if ix == 0 && !ch.is_ascii_alphabetic() {
            out.push('m');
            if ch.is_ascii_alphanumeric() {
                out.push(ch);
            } else {
                out.push('_');
            }
        } else if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    if out.is_empty() {
        "msg".to_string()
    } else {
        out
    }
}

fn serialize_pattern(
    pattern: &Pattern,
    target: &TargetConfig,
    locale: &str,
    msg_id: &str,
    warn_mf2_lossy: bool,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let mut out = String::new();
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t) => {
                if warn_mf2_lossy {
                    out.push_str(&escape_fluent_text(t));
                } else {
                    out.push_str(t);
                }
            }
            PatternElement::Variable(v) => out.push_str(&format!("{{ ${v} }}")),
            PatternElement::StringLiteral(s) => out.push_str(&format!("{{ \"{s}\" }}")),
            PatternElement::NumberLiteral(n) => out.push_str(&format!("{{ {n} }}")),
            PatternElement::FunctionCall {
                name,
                positional,
                named,
            } => {
                let mut args: Vec<String> = positional.iter().map(serialize_inline).collect();
                for (k, v) in named {
                    args.push(format!("{k}: {}", serialize_inline(v)));
                }
                out.push_str(&format!("{{ {name}({}) }}", args.join(", ")));
            }
            PatternElement::MessageRef { id, attribute } => match attribute {
                Some(attr) => out.push_str(&format!("{{ {id}.{attr} }}")),
                None => out.push_str(&format!("{{ {id} }}")),
            },
            PatternElement::TermRef {
                id,
                attribute,
                named_args,
            } => {
                let attr_part = attribute
                    .as_ref()
                    .map(|a| format!(".{a}"))
                    .unwrap_or_default();
                let args_part = if named_args.is_empty() {
                    String::new()
                } else {
                    let pairs: Vec<String> = named_args
                        .iter()
                        .map(|(k, v)| format!("{k}: {}", serialize_inline(v)))
                        .collect();
                    format!("({})", pairs.join(", "))
                };
                out.push_str(&format!("{{ -{id}{attr_part}{args_part} }}"));
            }
            PatternElement::Select { selector, variants } => {
                let has_default = variants.iter().any(|v| v.is_default);
                let last_ix = variants.len().saturating_sub(1);
                out.push_str(&format!("{{ {} ->\n", serialize_inline(selector)));
                for (ix, v) in variants.iter().enumerate() {
                    let is_def = v.is_default || (!has_default && ix == last_ix);
                    let star = if is_def { "*" } else { " " };
                    let key = match &v.key {
                        VariantKey::Identifier(s) | VariantKey::Number(s) => s,
                    };
                    out.push_str(&format!(
                        "   {star}[{key}] {}\n",
                        serialize_pattern(
                            &v.pattern,
                            target,
                            locale,
                            msg_id,
                            warn_mf2_lossy,
                            diagnostics
                        )
                    ));
                }
                out.push('}');
            }
            PatternElement::MultiSelect { variants, .. } => {
                if warn_mf2_lossy {
                    diagnostics.push(
                        CompilerDiagnostic::warning(
                            WarningCode::UnsupportedMultiSelector,
                            format!(
                                "multi-selector '.match' in '{msg_id}' cannot be represented as a flat Fluent selector; emitting fallback variant"
                            ),
                        )
                        .with_target(&target.id, TargetFormat::Fluent)
                        .with_locale(locale)
                        .with_message_id(msg_id),
                    );
                }
                if let Some(def) = default_match_variant(variants) {
                    out.push_str(&serialize_pattern(
                        &def.pattern,
                        target,
                        locale,
                        msg_id,
                        warn_mf2_lossy,
                        diagnostics,
                    ));
                }
            }
            PatternElement::Markup { name, .. } => {
                if warn_mf2_lossy {
                    diagnostics.push(
                        CompilerDiagnostic::warning(
                            WarningCode::UnsupportedMarkup,
                            format!(
                                "inline MF2 markup '{{#{name}}}' in '{msg_id}' is omitted in Fluent output"
                            ),
                        )
                        .with_target(&target.id, TargetFormat::Fluent)
                        .with_locale(locale)
                        .with_message_id(msg_id),
                    );
                }
            }
        }
    }
    out
}

fn serialize_inline(expr: &InlineExpr) -> String {
    match expr {
        InlineExpr::Variable(v) => format!("${v}"),
        InlineExpr::StringLiteral(s) => format!("\"{s}\""),
        InlineExpr::NumberLiteral(n) => n.clone(),
        InlineExpr::FunctionCall {
            name,
            positional,
            named,
        } => {
            if name == "string" && named.is_empty() && positional.len() == 1 {
                return serialize_inline(&positional[0]);
            }
            let mut args: Vec<String> = positional.iter().map(serialize_inline).collect();
            for (k, v) in named {
                args.push(format!("{k}: {}", serialize_inline(v)));
            }
            format!("{name}({})", args.join(", "))
        }
        InlineExpr::MessageRef { id, attribute } => match attribute {
            Some(attr) => format!("{id}.{attr}"),
            None => id.clone(),
        },
        InlineExpr::TermRef {
            id,
            attribute,
            named_args,
        } => {
            let attr_part = attribute
                .as_ref()
                .map(|a| format!(".{a}"))
                .unwrap_or_default();
            let args_part = if named_args.is_empty() {
                String::new()
            } else {
                let pairs: Vec<String> = named_args
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", serialize_inline(v)))
                    .collect();
                format!("({})", pairs.join(", "))
            };
            format!("-{id}{attr_part}{args_part}")
        }
    }
}

fn escape_fluent_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '{' => out.push_str("{\"{\"}"),
            '}' => out.push_str("{\"}\"}"),
            other => out.push(other),
        }
    }
    out
}
