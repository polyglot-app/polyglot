//! File-editor locale notes support: O(log N + visible) gutter icon provider, `.mf2`
//! multiline message-to-declaration-line index and data types for the synchronized File Editor
//! Notes rail.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{LineDecoration, LineDecorationProvider};
use gpui_kit::{App, SharedString};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

gpui_kit::actions!(
    polyglot_gui,
    [
        /// Opens the inline note editor for the right-clicked line in the File Editor.
        EditEditorNote,
        /// Deletes the existing note for the right-clicked message or line in the File Editor.
        DeleteEditorNote,
        /// Opens the right-clicked `.mf2` message in the Project Summary + Message Editor view.
        OpenInMessageEditor,
    ]
);

/// Zero-allocation, O(log N + visible) gutter icon provider for rows that have locale notes.
///
/// When `rows` is empty, `has_gutter_icons()` returns `false` so the editor does not reserve an
/// extra gutter column on files without notes.
pub struct NoteGutterProvider {
    rows: Rc<RefCell<BTreeSet<usize>>>,
}

impl NoteGutterProvider {
    /// Creates a new provider backed by the shared sorted set of 0-based rows with notes.
    pub fn new(rows: Rc<RefCell<BTreeSet<usize>>>) -> Self {
        Self { rows }
    }
}

impl LineDecorationProvider for NoteGutterProvider {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let icon: SharedString = IconName::MessageSquareText.path();
        let color = cx.theme().info;
        self.rows
            .borrow()
            .range(rows)
            .map(|&row| LineDecoration::new(row).with_gutter_icon(icon.clone(), color))
            .collect()
    }

    fn has_gutter_icons(&self) -> bool {
        !self.rows.borrow().is_empty()
    }
}

/// Target of a note displayed or edited in the File Editor Notes rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileNoteTarget {
    /// 1:1 locale note attached to an `.mf2` message key, pinned to its 0-based declaration line.
    Message {
        /// Message key (e.g. `"welcome-user"`).
        key: String,
        /// 0-based declaration line of the message in the active `.mf2` file.
        declaration_row: usize,
    },
    /// Per-line locale note attached to a plain-text document (`.md`, `.txt`, etc.).
    Document {
        /// Relative document path inside the locale folder (e.g. `"docs/guide.md"`).
        rel_path: String,
        /// Existing SQLite/Automerge note UUID when editing an existing note.
        note_id: Option<String>,
        /// 0-based line number in the document.
        row: usize,
    },
}

impl FileNoteTarget {
    /// Returns the 0-based line number where this note is pinned in the file editor.
    pub fn row(&self) -> usize {
        match self {
            Self::Message {
                declaration_row, ..
            } => *declaration_row,
            Self::Document { row, .. } => *row,
        }
    }

    /// Returns a stable key uniquely identifying this note slot in the Notes rail.
    pub fn slot_key(&self) -> String {
        match self {
            Self::Message { key, .. } => format!("msg:{key}"),
            Self::Document {
                rel_path,
                note_id,
                row,
            } => match note_id {
                Some(id) => format!("doc:{id}"),
                None => format!("doc:{rel_path}:{row}"),
            },
        }
    }
}

/// Renderable note item positioned in the File Editor's synchronized Notes rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileNoteCard {
    /// 0-based line number in the file editor.
    pub row: usize,
    /// Underlying message or document target.
    pub target: FileNoteTarget,
    /// Short header label (message key or `"Line N"`).
    pub label: String,
    /// Current note text body.
    pub body: String,
}

/// Sorted index mapping 0-based `.mf2` line ranges (including multiline plural/selector messages)
/// back to `(message_key, declaration_start_row)` in O(log M) time.
#[derive(Debug, Clone, Default)]
pub struct Mf2LineIndex {
    /// Sorted by `start_row`: `(start_row, end_row_inclusive, message_key)`.
    ranges: Vec<(usize, usize, String)>,
    /// Fast lookup from `message_key` -> `start_row`.
    key_to_row: BTreeMap<String, usize>,
}

impl Mf2LineIndex {
    /// Builds an index from `(message_key, 1_based_declaration_line)` pairs for a single `.mf2`
    /// file, assigning each message's span up to the line before the next declaration (or EOF).
    pub fn from_declarations(mut decls: Vec<(String, usize)>, total_lines: usize) -> Self {
        decls.retain(|(_, line)| *line > 0);
        decls.sort_by_key(|(_, line)| *line);
        decls.dedup_by(|a, b| a.1 == b.1);

        let last_row = total_lines.saturating_sub(1);
        let mut ranges = Vec::with_capacity(decls.len());
        let mut key_to_row = BTreeMap::new();
        for (ix, (key, one_based_line)) in decls.iter().enumerate() {
            let start_row = one_based_line.saturating_sub(1);
            let end_row = decls
                .get(ix + 1)
                .map(|(_, next_line)| next_line.saturating_sub(2).max(start_row))
                .unwrap_or(last_row.max(start_row));
            key_to_row.insert(key.clone(), start_row);
            ranges.push((start_row, end_row, key.clone()));
        }
        Self { ranges, key_to_row }
    }

    /// Resolves any 0-based `row` inside a message (including multiline plural/selector bodies)
    /// to `(message_key, declaration_start_row)` in O(log M) time.
    pub fn resolve_row(&self, row: usize) -> Option<(&str, usize)> {
        if self.ranges.is_empty() {
            return None;
        }
        let idx = self.ranges.partition_point(|(start, _, _)| *start <= row);
        if idx == 0 {
            return None;
        }
        let (start, end, key) = &self.ranges[idx - 1];
        if row <= *end {
            Some((key.as_str(), *start))
        } else {
            None
        }
    }

    /// Returns the 0-based declaration line of `key`, if present in this file.
    pub fn declaration_row_for_key(&self, key: &str) -> Option<usize> {
        self.key_to_row.get(key).copied()
    }
}
