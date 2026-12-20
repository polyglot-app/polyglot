//! Pure diagnostic grouping and row-flattening helpers for the GUI Diagnostics panel.
//!
//! Diagnostics that represent the same compiler issue across multiple locales for a target
//! (Option A: keyed by `(severity, code, target_id, message_id, normalized_message)`) are
//! collapsed into a single expandable [`DiagnosticListRow::GroupHeader`] with indented
//! [`DiagnosticListRow::GroupChild`] rows when expanded.

use polyglot_lib::{CompilerDiagnostic, Severity, WarningCode};
use std::collections::{HashMap, HashSet};

/// Grouping key identifying diagnostics that represent the same issue across locales.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiagnosticGroupKey {
    /// Severity level (`Error` or `Warning`).
    pub severity: Severity,
    /// Stable machine-readable diagnostic code (`W013`, `W008`, etc.).
    pub code: WarningCode,
    /// Target identifier, when the diagnostic is target-specific (`None` for catalog-level).
    pub target_id: Option<String>,
    /// Message or term identifier, when applicable (`None` for target-wide summaries like `W012`).
    pub message_id: Option<String>,
    /// Normalized message text with per-locale suffixes stripped where appropriate.
    pub normalized_message: String,
}

/// Flattened row rendered by the virtualized Diagnostics list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticListRow {
    /// Top-level compile failure banner (from `last_compile_error`).
    CompileError(String),
    /// Standalone diagnostic with only one occurrence.
    Single {
        /// Stable row index for accessibility IDs.
        diag_ix: usize,
        /// The diagnostic entry.
        diag: CompilerDiagnostic,
    },
    /// Collapsed or expanded header representing 2+ occurrences of the same diagnostic across locales.
    GroupHeader {
        /// Stable key used to toggle expansion state.
        group_key: DiagnosticGroupKey,
        /// First diagnostic in the group (used for code, target, key and fallback message).
        representative: CompilerDiagnostic,
        /// Distinct locales in encounter order.
        locales: Vec<String>,
        /// Total number of diagnostics in this group.
        count: usize,
        /// Whether child rows are currently visible below this header.
        expanded: bool,
    },
    /// Indented child occurrence belonging to an expanded [`DiagnosticListRow::GroupHeader`].
    GroupChild {
        /// Parent group key.
        group_key: DiagnosticGroupKey,
        /// 0-based index of this child within its parent group.
        child_ix: usize,
        /// True when this is the final child row of its parent group.
        is_last_child: bool,
        /// The individual diagnostic entry.
        diag: CompilerDiagnostic,
    },
}

/// Normalizes a diagnostic into its Option A [`DiagnosticGroupKey`].
pub fn diagnostic_group_key(diag: &CompilerDiagnostic) -> DiagnosticGroupKey {
    let (message_id, normalized_message) = match diag.code {
        WarningCode::MissingLocaleMessage => {
            // Strip `" but is missing in '<locale>'"` so all missing locales for the same key group together.
            let norm = diag
                .message
                .split(" but is missing in '")
                .next()
                .unwrap_or(&diag.message)
                .to_string();
            (diag.message_id.clone(), norm)
        }
        WarningCode::UnsupportedComment => {
            // Collapse per-locale comment summaries for the same target into one expandable group.
            (None, "unsupported-comment-summary".to_string())
        }
        _ => (diag.message_id.clone(), diag.message.clone()),
    };

    DiagnosticGroupKey {
        severity: diag.severity,
        code: diag.code,
        target_id: diag.target_id.clone(),
        message_id,
        normalized_message,
    }
}

/// Returns `(grouped_error_count, grouped_warning_count)` for toolbar and header badges.
pub fn grouped_diagnostic_counts(diagnostics: &[CompilerDiagnostic]) -> (usize, usize) {
    let mut seen_errors: HashSet<DiagnosticGroupKey> = HashSet::new();
    let mut seen_warnings: HashSet<DiagnosticGroupKey> = HashSet::new();

    for diag in diagnostics {
        let key = diagnostic_group_key(diag);
        match diag.severity {
            Severity::Error => {
                seen_errors.insert(key);
            }
            Severity::Warning => {
                seen_warnings.insert(key);
            }
        }
    }

    (seen_errors.len(), seen_warnings.len())
}

/// Groups diagnostics by [`DiagnosticGroupKey`] (sorting errors before warnings while preserving
/// encounter order within each severity) and flattens them into virtualized list rows.
pub fn build_diagnostic_rows(
    diagnostics: &[CompilerDiagnostic],
    last_err: Option<&str>,
    expanded_groups: &HashSet<DiagnosticGroupKey>,
) -> Vec<DiagnosticListRow> {
    let mut rows = Vec::new();
    if let Some(err) = last_err {
        rows.push(DiagnosticListRow::CompileError(err.to_string()));
    }
    if diagnostics.is_empty() {
        return rows;
    }

    struct GroupBucket<'a> {
        key: DiagnosticGroupKey,
        items: Vec<&'a CompilerDiagnostic>,
    }

    let mut group_order: Vec<GroupBucket<'_>> = Vec::new();
    let mut key_to_ix: HashMap<DiagnosticGroupKey, usize> = HashMap::new();

    for diag in diagnostics {
        let key = diagnostic_group_key(diag);
        if let Some(&bucket_ix) = key_to_ix.get(&key) {
            group_order[bucket_ix].items.push(diag);
        } else {
            let bucket_ix = group_order.len();
            key_to_ix.insert(key.clone(), bucket_ix);
            group_order.push(GroupBucket {
                key,
                items: vec![diag],
            });
        }
    }

    // Sort errors above warnings while keeping original order within each severity.
    group_order.sort_by_key(|b| match b.key.severity {
        Severity::Error => 0u8,
        Severity::Warning => 1u8,
    });

    for (diag_ix, bucket) in group_order.into_iter().enumerate() {
        if bucket.items.len() == 1 {
            rows.push(DiagnosticListRow::Single {
                diag_ix,
                diag: bucket.items[0].clone(),
            });
        } else {
            let mut locales = Vec::new();
            for item in &bucket.items {
                if let Some(loc) = item.locale.as_ref()
                    && !locales.contains(loc)
                {
                    locales.push(loc.clone());
                }
            }
            let expanded = expanded_groups.contains(&bucket.key);
            let representative = bucket.items[0].clone();
            let count = bucket.items.len();
            rows.push(DiagnosticListRow::GroupHeader {
                group_key: bucket.key.clone(),
                representative,
                locales,
                count,
                expanded,
            });
            if expanded {
                let child_len = bucket.items.len();
                for (child_ix, item) in bucket.items.into_iter().enumerate() {
                    rows.push(DiagnosticListRow::GroupChild {
                        group_key: bucket.key.clone(),
                        child_ix,
                        is_last_child: child_ix + 1 == child_len,
                        diag: item.clone(),
                    });
                }
            }
        }
    }

    rows
}

/// Formats a compact locale list preview such as `"de, es, fr"` or `"de, es, fr +2"`.
pub fn format_locales_preview(locales: &[String], max_inline: usize) -> String {
    if locales.len() <= max_inline {
        locales.join(", ")
    } else {
        let shown = locales[..max_inline].join(", ");
        let rest = locales.len() - max_inline;
        format!("{shown} +{rest}")
    }
}
