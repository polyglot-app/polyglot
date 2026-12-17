use crate::config::TargetConfig;
use crate::emitters::common::{
    CompiledFile, TargetCompileResult, generated_preamble, resolve_locale_entries,
    warn_missing_locale_messages, warn_standalone_terms,
};
use crate::emitters::icu::format_icu_v1_pattern;
use crate::ir::ProjectCatalog;
use std::path::PathBuf;

/// Emits Java `.properties` localization bundles (`messages_<locale>.properties`) compatible with
/// Java `ResourceBundle`, Spring `MessageSource`, and Minecraft plugins.
pub fn emit_java_properties(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> TargetCompileResult {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let java_locale = locale_str.replace('-', "_");
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut out = format!("# {preamble}\n\n");

        for entry in &entries {
            if target.include_comments
                && let Some(comment) = &entry.comment
            {
                write_properties_comment(&mut out, comment);
            }

            let formatted =
                format_icu_v1_pattern(&entry.pattern, entry, &locale_str, target, &mut diagnostics);
            let escaped_key = escape_properties_key(&entry.key);
            let escaped_val = escape_properties_value(&formatted);
            out.push_str(&escaped_key);
            out.push_str(" = ");
            out.push_str(&escaped_val);
            out.push('\n');
        }

        files.push(CompiledFile::text(
            PathBuf::from(format!("messages_{java_locale}.properties")),
            out,
        ));
    }

    TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    }
}

/// Escapes a Java `.properties` key according to `java.util.Properties` rules.
fn write_properties_comment(out: &mut String, comment: &str) {
    for line in comment.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push_str("#\n");
        } else {
            out.push_str("# ");
            out.push_str(trimmed);
            out.push('\n');
        }
    }
}

/// Escapes a Java `.properties` key according to `java.util.Properties` rules.
fn escape_properties_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for ch in key.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '=' => out.push_str("\\="),
            ':' => out.push_str("\\:"),
            ' ' => out.push_str("\\ "),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{000C}' => out.push_str("\\f"),
            c => out.push(c),
        }
    }
    out
}

/// Escapes a Java `.properties` value according to `java.util.Properties` rules (UTF-8, Java 9+).
/// Leading spaces and tabs are escaped so `Properties.load` preserves them.
fn escape_properties_value(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    let mut in_leading_ws = true;
    for ch in val.chars() {
        if in_leading_ws && matches!(ch, ' ' | '\t') {
            match ch {
                ' ' => out.push_str("\\ "),
                '\t' => out.push_str("\\t"),
                _ => {}
            }
            continue;
        }
        in_leading_ws = false;
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{000C}' => out.push_str("\\f"),
            c => out.push(c),
        }
    }
    out
}
