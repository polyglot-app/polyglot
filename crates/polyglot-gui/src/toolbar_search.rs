//! Pure grouping, icon selection and keyboard-stepping helpers for the toolbar fuzzy FTS5
//! search autocomplete dropdown.

use gpui_kit::assets::IconName;
use polyglot_lib::{SearchDocType, SearchHit};
use std::collections::{HashMap, HashSet};

/// A single FTS5 search hit scoped to an open project tab in the current window.
#[derive(Debug, Clone, PartialEq)]
pub struct ScopedSearchHit {
    /// Index of the open project tab that produced this hit.
    pub project_ix: usize,
    /// Display name of the project.
    pub project_name: String,
    /// Underlying FTS5 search hit.
    pub hit: SearchHit,
}

/// Flattened display row inside the floating toolbar search dropdown.
#[derive(Debug, Clone, PartialEq)]
pub enum FlatSearchRow {
    /// Non-selectable header emitted when 2+ hits share the same `(project_ix, entry_key)`.
    GroupHeader {
        /// Index of the project containing the grouped hits.
        project_ix: usize,
        /// Display name of the project.
        project_name: String,
        /// Shared message, term or entry key for the group.
        entry_key: String,
        /// Number of child hits belonging to this group.
        hit_count: usize,
    },
    /// Selectable hit row (indented when `indented == true`, i.e. child of a `GroupHeader`).
    Hit {
        /// Scoped search hit rendered by this row.
        item: ScopedSearchHit,
        /// Whether this row is visually indented under a [`FlatSearchRow::GroupHeader`].
        indented: bool,
    },
    /// Selectable hit row returned by a [`crate::extension::StudioExtension`] FTS5 search provider.
    ExtensionHit {
        /// Extension search hit rendered by this row.
        hit: crate::extension::ExtensionSearchHit,
    },
}

impl FlatSearchRow {
    /// Returns `true` if this row can be highlighted and activated via keyboard or click.
    pub fn is_selectable(&self) -> bool {
        matches!(self, Self::Hit { .. } | Self::ExtensionHit { .. })
    }
}

/// Groups fuzzy search hits by `(project_ix, entry_key)` while preserving best-rank ordering.
///
/// - When 2 or more hits match the same non-empty `entry_key` in the same project (for example
///   multiple locales or both a message and its comment), emits a [`FlatSearchRow::GroupHeader`]
///   followed by indented [`FlatSearchRow::Hit`] rows.
/// - Single hits (or file-level resource comments with empty `entry_key`) emit one unindented
///   [`FlatSearchRow::Hit`] row.
pub fn group_search_hits(hits: Vec<ScopedSearchHit>) -> Vec<FlatSearchRow> {
    let mut order: Vec<(usize, String)> = Vec::new();
    let mut grouped: HashMap<(usize, String), Vec<ScopedSearchHit>> = HashMap::new();
    let mut seen_glossary_refs: HashSet<String> = HashSet::new();
    let mut standalone_counter = 0usize;

    for scoped in hits {
        if scoped.hit.doc_type == SearchDocType::GlossaryTerm
            && !seen_glossary_refs.insert(scoped.hit.source_ref.clone())
        {
            continue;
        }
        let key = if scoped.hit.entry_key.trim().is_empty() {
            standalone_counter += 1;
            format!("\0standalone:{standalone_counter}")
        } else {
            scoped.hit.entry_key.clone()
        };
        let group_key = (scoped.project_ix, key);
        if !grouped.contains_key(&group_key) {
            order.push(group_key.clone());
        }
        grouped.entry(group_key).or_default().push(scoped);
    }

    let mut rows = Vec::new();
    for group_key in order {
        let Some(mut items) = grouped.remove(&group_key) else {
            continue;
        };
        let (project_ix, key) = group_key;
        if items.len() >= 2 && !key.starts_with('\0') {
            let project_name = items
                .first()
                .map(|i| i.project_name.clone())
                .unwrap_or_default();
            // Sort grouped children stably: locale ascending, then messages before comments/annotations.
            items.sort_by(|a, b| {
                a.hit.locale.cmp(&b.hit.locale).then_with(|| {
                    doc_type_sort_order(a.hit.doc_type).cmp(&doc_type_sort_order(b.hit.doc_type))
                })
            });
            rows.push(FlatSearchRow::GroupHeader {
                project_ix,
                project_name,
                entry_key: key,
                hit_count: items.len(),
            });
            for item in items {
                rows.push(FlatSearchRow::Hit {
                    item,
                    indented: true,
                });
            }
        } else {
            for item in items {
                rows.push(FlatSearchRow::Hit {
                    item,
                    indented: false,
                });
            }
        }
    }
    rows
}

fn doc_type_sort_order(doc_type: SearchDocType) -> u8 {
    match doc_type {
        SearchDocType::Message => 0,
        SearchDocType::Attribute => 1,
        SearchDocType::Term => 2,
        SearchDocType::Comment => 3,
        SearchDocType::ResourceComment => 4,
        SearchDocType::GlossaryTerm => 5,
        SearchDocType::Document => 6,
        SearchDocType::Note => 7,
    }
}

/// Returns the first selectable row index in `rows`, if any.
pub fn first_selectable_index(rows: &[FlatSearchRow]) -> Option<usize> {
    rows.iter().position(FlatSearchRow::is_selectable)
}

/// Steps keyboard selection forward (`delta > 0`) or backward (`delta < 0`), skipping
/// non-selectable [`FlatSearchRow::GroupHeader`] rows and wrapping cleanly at the ends.
pub fn step_selectable_index(
    rows: &[FlatSearchRow],
    current: Option<usize>,
    delta: isize,
) -> Option<usize> {
    let selectable: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter_map(|(ix, row)| row.is_selectable().then_some(ix))
        .collect();
    if selectable.is_empty() {
        return None;
    }
    let Some(cur) = current else {
        return if delta >= 0 {
            selectable.first().copied()
        } else {
            selectable.last().copied()
        };
    };
    let pos = selectable.iter().position(|&ix| ix == cur).unwrap_or(0) as isize;
    let len = selectable.len() as isize;
    let next_pos = (pos + delta).rem_euclid(len) as usize;
    selectable.get(next_pos).copied()
}

/// Maps a [`SearchDocType`] to a distinct UI icon so messages, terms, comments and notes
/// are immediately distinguishable in the dropdown.
pub fn icon_for_doc_type(doc_type: SearchDocType) -> IconName {
    match doc_type {
        SearchDocType::Message | SearchDocType::Attribute => IconName::Languages,
        SearchDocType::Term => IconName::FileCode,
        SearchDocType::Comment | SearchDocType::ResourceComment => IconName::Info,
        SearchDocType::GlossaryTerm => IconName::Lock,
        SearchDocType::Document => IconName::File,
        SearchDocType::Note => IconName::Info,
    }
}

/// Normalizes multi-line content into a compact single-line snippet for autocomplete rows.
pub fn format_search_snippet(raw: &str, max_chars: usize) -> String {
    let single_line: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}
