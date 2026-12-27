//! Project-wide translation status overview rendered when a configured project is opened
//! or when its project root is selected in the left workspace tree.

use crate::i18n::{keys, t, tf};
use crate::scroll_memory::ScrollPositionMemory;
use crate::workspace_model::CompileStatus;
use crate::{
    MessageStatusBadge, status_chip, summary_locale_badge_style, text_tooltip, with_tooltip,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, SelectAll};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListOffset,
    ListState, Modifiers, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    list, px,
};
use polyglot_lib::{
    DocumentItemState, DocumentItemStatus, DuplicateKeyOccurrence, ExtraKeyEntry,
    LocaleDocumentStatusSummary, LocaleItemState, LocaleStatusSummary, MessageStatusEntry,
    PlainTextFormat, ProjectDocumentsStatusSummary, ProjectStatusSummary, SourceFormat, SpanInfo,
    TranslationOrigin, format_history_timestamp,
};
use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Navigation events emitted by [`ProjectSummaryView`] back to `PolyglotStudio`.
#[derive(Debug, Clone)]
pub enum ProjectSummaryEvent {
    /// Open the source/target file and jump cursor to the span's `(line, column)` if available.
    /// When `project_ix` is `Some`, `PolyglotStudio` focuses that project before jumping.
    JumpToSpan {
        project_ix: Option<usize>,
        span: SpanInfo,
    },
    /// Explicitly open the source/target file in the raw text editor and jump to the span's
    /// definition line, bypassing `prefer_message_editor`.
    GoToMessageInFile {
        project_ix: Option<usize>,
        span: SpanInfo,
    },
    /// Open a localized plain-text document in the editor (falling back to source locale if missing).
    OpenDocument {
        project_ix: Option<usize>,
        locale: String,
        rel_path: String,
    },
    /// Open `polyglot.toml` to configure locales or targets.
    OpenConfig,
    /// Open the workspace configuration editor for the active workspace overview.
    OpenWorkspaceConfig,
    /// Open the side-by-side message editor panel for a source message key.
    EditMessage {
        project_ix: Option<usize>,
        key: String,
    },
    /// Open the History sidebar filtered to a specific message key (and optional locale).
    ShowMessageHistory {
        project_ix: Option<usize>,
        key: String,
        locale: Option<String>,
    },
    /// Open the History sidebar filtered to a specific document path (and optional locale).
    ShowDocumentHistory {
        project_ix: Option<usize>,
        rel_path: String,
        locale: Option<String>,
    },
    /// Delete a plain-text document across all locale folders in the project (after confirmation).
    DeleteDocument {
        project_ix: Option<usize>,
        rel_path: String,
    },
    /// Add the message's source text to the project's Protected Terms glossary,
    /// creating the glossary if it does not exist yet.
    DoNotTranslate {
        project_ix: Option<usize>,
        key: String,
        source_preview: String,
    },
    /// Accept an identical-to-source target translation as translated (or revoke it back to
    /// untranslated).
    SetApprovedIdentical {
        project_ix: Option<usize>,
        key: String,
        locale: String,
        approved: bool,
    },
    /// Mark a stale ("Needs update") target translation as up to date with the current source.
    MarkUpToDate {
        project_ix: Option<usize>,
        key: String,
        locale: String,
    },
    /// Mark a stale ("Needs update") target plain-text document as up to date with the current
    /// source document.
    MarkDocumentUpToDate {
        project_ix: Option<usize>,
        locale: String,
        rel_path: String,
    },
    /// Delete a message key (including multiline declarations) across all language files in the
    /// project and re-compile outputs.
    DeleteMessage {
        project_ix: Option<usize>,
        key: String,
    },
    /// Add multiple selected messages' source texts to their project Protected Terms glossaries.
    DoNotTranslateMany {
        items: Vec<(Option<usize>, String, String)>,
    },
    /// Delete multiple selected message keys across all language files (after confirmation).
    DeleteMessages { items: Vec<(Option<usize>, String)> },
    /// Emitted when any summary filter (status, locale or search query) changes.
    FiltersChanged,
    /// Emitted when the user scrolls the summary list so UI state persistence can save the offset.
    ScrollChanged,
}

/// Snapshot of a single project within a workspace, passed to [`ProjectSummaryView::sync_workspace`].
#[derive(Debug, Clone)]
pub struct WorkspaceProjectSlice {
    pub project_ix: usize,
    pub project_name: String,
    pub project_root: PathBuf,
    pub source_format: SourceFormat,
    pub source_locale: String,
    pub target_count: usize,
    pub compile_status: CompileStatus,
    pub summary: Option<ProjectStatusSummary>,
}

#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct WorkspaceProjectGroup {
    project_ix: usize,
    project_name: String,
    project_root: PathBuf,
    source_locale: String,
    item_range: Range<usize>,
    doc_range: Range<usize>,
}

#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct WorkspaceAggregation {
    project_count: usize,
    pub overall_completion_pct: Option<u8>,
    pub overall_documents_completion_pct: Option<u8>,
    pub groups: Vec<WorkspaceProjectGroup>,
    pub item_group_ix: Vec<usize>,
    dup_group_ix: Vec<usize>,
    extra_group_ix: Vec<usize>,
    pub doc_entries: Vec<DocumentRowEntry>,
}

/// Active top-level tab inside [`ProjectSummaryView`] when plain-text documents exist.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SummaryTab {
    #[default]
    Messages,
    Documents,
}

/// Filter pills for the Documents tab inside [`ProjectSummaryView`].
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum DocumentSummaryFilter {
    #[default]
    All,
    Issues,
    Missing,
    Untranslated,
    Stale,
    Extra,
    Translated,
}

/// Aggregated row entry for a localized plain-text document across target locales.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct DocumentRowEntry {
    pub project_ix: Option<usize>,
    pub source_locale: String,
    pub rel_path: String,
    pub format: PlainTextFormat,
    pub is_extra_only: bool,
    pub locales: BTreeMap<String, DocumentItemStatus>,
}

/// Aggregated statistics for the Documents tab.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct DocumentSummaryStats {
    pub total_source_documents: usize,
    pub total_translated: usize,
    pub total_untranslated: usize,
    pub total_stale: usize,
    pub total_missing: usize,
    pub total_extra: usize,
    pub issues_count: usize,
    pub overall_completion_pct: Option<u8>,
    pub has_documents: bool,
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SummaryFilter {
    #[default]
    All,
    Issues,
    Missing,
    Untranslated,
    NeedsUpdate,
    Protected,
    Duplicates,
    Extra,
    Translated,
}

/// Number of fixed top rows when a summary is loaded (`Header`, `StatsStrip`, `LocalesSection`,
/// `FilterToolbar`). Filtering and searching only splice rows at indices `PREFIX_ROW_COUNT..`.
#[doc(hidden)]
pub const PREFIX_ROW_COUNT: usize = 4;

/// Estimated row height used to seed unmeasured items so the scrollbar thumb is sized accurately
/// on the first frame without eagerly measuring off-screen rows.
const ESTIMATED_ROW_HEIGHT_PX: f32 = 68.0;

/// Overdraw buffer above and below the viewport to prevent flicker during fast scrolling.
const LIST_OVERDRAW_PX: f32 = 240.0;

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryRow {
    Header,
    StatsStrip,
    LocalesSection,
    FilterToolbar,
    DuplicatesHeading {
        count: usize,
    },
    DuplicateItem {
        dup_ix: usize,
        is_first: bool,
        is_last: bool,
    },
    ExtrasHeading {
        count: usize,
    },
    ExtraItem {
        extra_ix: usize,
        is_first: bool,
        is_last: bool,
    },
    MessagesHeading {
        shown: usize,
        total: usize,
    },
    MessagesEmpty {
        no_source_messages: bool,
    },
    ProjectGroupHeading {
        group_ix: usize,
        shown: usize,
        total: usize,
        is_first_group: bool,
    },
    MessageItem {
        item_ix: usize,
        is_first: bool,
        is_last: bool,
        is_group_end: bool,
    },
    DocumentsHeading {
        shown: usize,
        total: usize,
    },
    DocumentsEmpty,
    DocumentProjectGroupHeading {
        group_ix: usize,
        shown: usize,
        total: usize,
        is_first_group: bool,
    },
    DocumentItem {
        doc_ix: usize,
        is_first: bool,
        is_last: bool,
        is_group_end: bool,
    },
}

/// Interactive project or workspace overview backed by [`ProjectStatusSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum SummaryScrollKey {
    Project(PathBuf),
    Workspace(PathBuf),
}

pub struct ProjectSummaryView {
    focus_handle: FocusHandle,
    project_name: String,
    project_root: PathBuf,
    source_format: SourceFormat,
    source_locale: String,
    target_count: usize,
    compile_status: CompileStatus,
    summary: Option<Arc<ProjectStatusSummary>>,
    workspace_agg: Option<WorkspaceAggregation>,
    list_state: ListState,
    scroll_memory: ScrollPositionMemory<SummaryScrollKey>,
    pending_scroll_restore: Option<ListOffset>,
    last_emitted_scroll: ListOffset,
    cached_rows: Vec<SummaryRow>,
    cached_visible_locales: Vec<usize>,
    cached_visible_doc_locales: Vec<usize>,
    cached_issues_count: usize,
    cached_doc_entries: Vec<DocumentRowEntry>,
    cached_doc_stats: DocumentSummaryStats,
    search_input: Entity<InputState>,
    search_query: String,
    active_tab: SummaryTab,
    filter: SummaryFilter,
    doc_filter: DocumentSummaryFilter,
    locale_filters: Vec<String>,
    locale_filter_anchor: Option<String>,
    locales_expanded: bool,
    has_protected_glossary: bool,
    noted_message_keys: HashSet<(Option<usize>, String)>,
    noted_document_paths: HashSet<(Option<usize>, String)>,
    selected_messages: HashSet<(Option<usize>, String)>,
    selection_anchor: Option<(Option<usize>, String)>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProjectSummaryEvent> for ProjectSummaryView {}

impl Focusable for ProjectSummaryView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ProjectSummaryView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(t(keys::SUMMARY_SEARCH_PLACEHOLDER)));
        let search_sub = cx.subscribe_in(&search_input, window, Self::on_search_event);
        let list_state = ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX));
        let weak_self = cx.entity().downgrade();
        list_state.set_scroll_handler(move |_ev, _window, cx| {
            // GPUI invokes `scroll_handler` while `ListState`'s internal `RefCell` is still
            // mutably borrowed; defer reading `logical_scroll_top()` until the borrow drops.
            let weak_self = weak_self.clone();
            cx.defer(move |cx| {
                let _ = weak_self.update(cx, Self::handle_scroll_change);
            });
        });

        Self {
            focus_handle: cx.focus_handle(),
            project_name: String::new(),
            project_root: PathBuf::new(),
            source_format: SourceFormat::default(),
            source_locale: String::new(),
            target_count: 0,
            compile_status: CompileStatus::NoProject,
            summary: None,
            workspace_agg: None,
            list_state,
            scroll_memory: ScrollPositionMemory::new(),
            pending_scroll_restore: None,
            last_emitted_scroll: ListOffset::default(),
            cached_rows: Vec::new(),
            cached_visible_locales: Vec::new(),
            cached_visible_doc_locales: Vec::new(),
            cached_issues_count: 0,
            cached_doc_entries: Vec::new(),
            cached_doc_stats: DocumentSummaryStats::default(),
            search_input,
            search_query: String::new(),
            active_tab: SummaryTab::Messages,
            filter: SummaryFilter::All,
            doc_filter: DocumentSummaryFilter::All,
            locale_filters: Vec::new(),
            locale_filter_anchor: None,
            locales_expanded: true,
            has_protected_glossary: false,
            noted_message_keys: HashSet::new(),
            noted_document_paths: HashSet::new(),
            selected_messages: HashSet::new(),
            selection_anchor: None,
            _subscriptions: vec![search_sub],
        }
    }

    fn handle_scroll_change(&mut self, cx: &mut Context<Self>) {
        if self.pending_scroll_restore.is_some() {
            return;
        }
        let current = self.list_state.logical_scroll_top();
        if current != self.last_emitted_scroll {
            self.last_emitted_scroll = current;
            cx.emit(ProjectSummaryEvent::ScrollChanged);
        }
    }

    /// Updates the cached sets of `(project_ix, key/rel_path)` items that have notes in any
    /// locale. No-ops without notifying when the sets are unchanged.
    pub fn set_noted_targets(
        &mut self,
        messages: HashSet<(Option<usize>, String)>,
        documents: HashSet<(Option<usize>, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.noted_message_keys == messages && self.noted_document_paths == documents {
            return;
        }
        self.noted_message_keys = messages;
        self.noted_document_paths = documents;
        cx.notify();
    }

    fn has_message_note(&self, project_ix: Option<usize>, key: &str) -> bool {
        if self.noted_message_keys.is_empty() {
            return false;
        }
        self.noted_message_keys
            .contains(&(project_ix, key.to_string()))
    }

    fn has_document_note(&self, project_ix: Option<usize>, rel_path: &str) -> bool {
        if self.noted_document_paths.is_empty() {
            return false;
        }
        self.noted_document_paths
            .contains(&(project_ix, rel_path.to_string()))
    }

    /// Returns the currently selected `(project_ix, key)` message identifiers.
    pub fn selected_messages(&self) -> &HashSet<(Option<usize>, String)> {
        &self.selected_messages
    }

    /// Returns the number of currently selected messages.
    pub fn selected_message_count(&self) -> usize {
        self.selected_messages.len()
    }

    /// Returns `true` when `(project_ix, key)` is part of the active selection.
    pub fn is_message_selected(&self, project_ix: Option<usize>, key: &str) -> bool {
        self.selected_messages
            .contains(&(project_ix, key.to_string()))
    }

    /// Sets the single selected message (or clears selection when `key` is `None`).
    pub fn set_selected_message(
        &mut self,
        project_ix: Option<usize>,
        key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.selected_messages.clear();
        if let Some(k) = key {
            let id = (project_ix, k);
            self.selected_messages.insert(id.clone());
            self.selection_anchor = Some(id);
        } else {
            self.selection_anchor = None;
        }
        cx.notify();
    }

    /// Selects all currently visible message items in the summary list.
    pub fn select_all_visible_messages(&mut self, cx: &mut Context<Self>) {
        if self.active_tab != SummaryTab::Messages {
            return;
        }
        let visible = self.filtered_message_targets();
        self.selected_messages.clear();
        for target in &visible {
            self.selected_messages.insert(target.clone());
        }
        if self.selection_anchor.is_none() {
            self.selection_anchor = visible.first().cloned();
        }
        cx.notify();
    }

    /// Clears all selected message items.
    pub fn clear_message_selection(&mut self, cx: &mut Context<Self>) {
        if !self.selected_messages.is_empty() || self.selection_anchor.is_some() {
            self.selected_messages.clear();
            self.selection_anchor = None;
            cx.notify();
        }
    }

    /// Handles a message row click with optional Shift (range) or Ctrl/Cmd (toggle) modifiers.
    pub fn handle_message_row_click(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        mods: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let id = (project_ix, key.clone());
        let toggle_mod = mods.control || mods.platform;

        if mods.shift {
            let visible = self.filtered_message_targets();
            let clicked_pos = visible.iter().position(|t| t == &id);
            let anchor_pos = self
                .selection_anchor
                .as_ref()
                .and_then(|anchor| visible.iter().position(|t| t == anchor));
            if let (Some(a), Some(b)) = (anchor_pos, clicked_pos) {
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                if !toggle_mod {
                    self.selected_messages.clear();
                }
                for target in &visible[lo..=hi] {
                    self.selected_messages.insert(target.clone());
                }
            } else {
                if !toggle_mod {
                    self.selected_messages.clear();
                }
                self.selected_messages.insert(id.clone());
                self.selection_anchor = Some(id);
            }
            cx.notify();
            return;
        }

        if toggle_mod {
            if !self.selected_messages.remove(&id) {
                self.selected_messages.insert(id.clone());
            }
            self.selection_anchor = Some(id);
            cx.notify();
            return;
        }

        self.selected_messages.clear();
        self.selected_messages.insert(id.clone());
        self.selection_anchor = Some(id);
        cx.emit(ProjectSummaryEvent::EditMessage { project_ix, key });
        cx.notify();
    }

    fn selected_message_items_with_previews(&self) -> Vec<(Option<usize>, String, String)> {
        let Some(summary) = self.summary.as_ref() else {
            return Vec::new();
        };
        self.cached_rows
            .iter()
            .filter_map(|row| match row {
                SummaryRow::MessageItem { item_ix, .. } => {
                    let item = summary.items.get(*item_ix)?;
                    let (proj_ix, _) = self.item_project_context(*item_ix);
                    if self
                        .selected_messages
                        .contains(&(proj_ix, item.key.clone()))
                    {
                        Some((proj_ix, item.key.clone(), item.source_preview.clone()))
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .collect()
    }

    fn prune_selection_to_visible(&mut self) {
        if self.selected_messages.is_empty() && self.selection_anchor.is_none() {
            return;
        }
        let visible: HashSet<(Option<usize>, String)> =
            self.filtered_message_targets().into_iter().collect();
        self.selected_messages.retain(|id| visible.contains(id));
        if self
            .selection_anchor
            .as_ref()
            .is_some_and(|a| !visible.contains(a))
        {
            self.selection_anchor = None;
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
        {
            return;
        }
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if self.active_tab == SummaryTab::Messages
            && key.eq_ignore_ascii_case("a")
            && (mods.platform || mods.control)
            && !mods.alt
            && !mods.shift
            && !mods.function
        {
            self.select_all_visible_messages(cx);
            cx.stop_propagation();
            return;
        }
        if key == "escape"
            && !mods.control
            && !mods.alt
            && !mods.platform
            && !mods.function
            && self.selected_messages.len() > 1
        {
            self.clear_message_selection(cx);
            cx.stop_propagation();
        }
    }

    /// Returns the currently active summary tab (`Messages` or `Documents`).
    pub fn active_tab(&self) -> SummaryTab {
        self.active_tab
    }

    /// Returns the latest status summary currently rendered by this view, if any.
    pub fn status_summary(&self) -> Option<&ProjectStatusSummary> {
        self.summary.as_deref()
    }

    /// Returns `true` when any message filter (status pill, locale filter or search query) is active.
    pub fn has_active_message_filter(&self) -> bool {
        self.filter != SummaryFilter::All
            || !self.locale_filters.is_empty()
            || !self.search_query.trim().is_empty()
    }

    /// Returns the currently active message status filter.
    pub fn active_message_filter(&self) -> SummaryFilter {
        self.filter
    }

    /// Returns the currently active language filters (BCP 47 locale tags), if any.
    pub fn active_locale_filters(&self) -> &[String] {
        &self.locale_filters
    }

    /// Returns the sole active language filter (BCP 47 locale tag) when exactly one is selected.
    pub fn active_locale_filter(&self) -> Option<&str> {
        (self.locale_filters.len() == 1).then(|| self.locale_filters[0].as_str())
    }

    /// Sets or clears a single active language filter, rebuilds summary rows and notifies listeners.
    pub fn set_locale_filter(&mut self, locale: Option<String>, cx: &mut Context<Self>) {
        self.set_locale_filters(locale.into_iter().collect(), cx);
    }

    /// Sets the active language filters, rebuilds summary rows and notifies listeners.
    pub fn set_locale_filters(&mut self, locales: Vec<String>, cx: &mut Context<Self>) {
        let mut deduped = Vec::with_capacity(locales.len());
        for loc in locales {
            if !deduped.contains(&loc) {
                deduped.push(loc);
            }
        }
        if self.locale_filters != deduped {
            self.locale_filter_anchor = deduped.last().cloned();
            self.locale_filters = deduped;
            self.rebuild_rows(false, cx);
            cx.emit(ProjectSummaryEvent::FiltersChanged);
            cx.notify();
        }
    }

    /// Clears all active language filters, rebuilds summary rows and notifies listeners.
    pub fn clear_locale_filters(&mut self, cx: &mut Context<Self>) {
        if !self.locale_filters.is_empty() {
            self.locale_filters.clear();
            self.locale_filter_anchor = None;
            self.rebuild_rows(false, cx);
            cx.emit(ProjectSummaryEvent::FiltersChanged);
            cx.notify();
        }
    }

    /// Returns whether the collapsible Languages filter section is currently expanded.
    pub fn is_locales_expanded(&self) -> bool {
        self.locales_expanded
    }

    /// Toggles the collapsible Languages filter section and remeasures its virtualized list row.
    pub fn toggle_locales_expanded(&mut self, cx: &mut Context<Self>) {
        self.locales_expanded = !self.locales_expanded;
        if let Some(ix) = self
            .cached_rows
            .iter()
            .position(|r| matches!(r, SummaryRow::LocalesSection))
            && ix < self.list_state.item_count()
        {
            self.list_state.remeasure_items(ix..ix + 1);
        }
        cx.notify();
    }

    fn visible_locale_tags(&self, for_documents: bool) -> Vec<String> {
        let Some(summary) = self.summary.as_ref() else {
            return Vec::new();
        };
        if for_documents {
            self.cached_visible_doc_locales
                .iter()
                .filter_map(|&ix| summary.documents.locales.get(ix).map(|l| l.locale.clone()))
                .collect()
        } else {
            self.cached_visible_locales
                .iter()
                .filter_map(|&ix| summary.locales.get(ix).map(|l| l.locale.clone()))
                .collect()
        }
    }

    fn push_unique_locale(&mut self, locale: String) {
        if !self.locale_filters.contains(&locale) {
            self.locale_filters.push(locale);
        }
    }

    fn apply_shift_locale_selection(
        &mut self,
        locale: String,
        toggle_mod: bool,
        for_documents: bool,
    ) {
        let visible = self.visible_locale_tags(for_documents);
        let clicked_pos = visible.iter().position(|l| l == &locale);
        let anchor_pos = self
            .locale_filter_anchor
            .as_ref()
            .and_then(|anchor| visible.iter().position(|l| l == anchor));
        if !toggle_mod {
            self.locale_filters.clear();
        }
        if let (Some(a), Some(b)) = (anchor_pos, clicked_pos) {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            for loc in &visible[lo..=hi] {
                self.push_unique_locale(loc.clone());
            }
        } else {
            self.push_unique_locale(locale.clone());
            self.locale_filter_anchor = Some(locale);
        }
    }

    fn handle_locale_row_click(
        &mut self,
        locale: String,
        mods: Modifiers,
        for_documents: bool,
        cx: &mut Context<Self>,
    ) {
        let toggle_mod = mods.control || mods.platform;
        if mods.shift {
            self.apply_shift_locale_selection(locale, toggle_mod, for_documents);
        } else if toggle_mod {
            if let Some(pos) = self.locale_filters.iter().position(|l| l == &locale) {
                self.locale_filters.remove(pos);
            } else {
                self.locale_filters.push(locale.clone());
            }
            self.locale_filter_anchor = Some(locale);
        } else if self.locale_filters.len() == 1 && self.locale_filters[0] == locale {
            self.locale_filters.clear();
            self.locale_filter_anchor = None;
        } else {
            self.locale_filters.clear();
            self.locale_filters.push(locale.clone());
            self.locale_filter_anchor = Some(locale);
        }
        self.rebuild_rows(false, cx);
        cx.emit(ProjectSummaryEvent::FiltersChanged);
        cx.notify();
    }

    /// Returns the active message status filter.
    pub fn message_filter(&self) -> SummaryFilter {
        self.filter
    }

    /// Returns the active documents status filter.
    pub fn document_filter(&self) -> DocumentSummaryFilter {
        self.doc_filter
    }

    /// Sets the active message status filter, rebuilds summary rows and notifies listeners.
    pub fn set_message_filter(&mut self, filter: SummaryFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.rebuild_rows(false, cx);
            cx.emit(ProjectSummaryEvent::FiltersChanged);
            cx.notify();
        }
    }

    /// Sets the active documents status filter, rebuilds summary rows and notifies listeners.
    pub fn set_document_filter(&mut self, filter: DocumentSummaryFilter, cx: &mut Context<Self>) {
        if self.doc_filter != filter {
            self.doc_filter = filter;
            self.rebuild_rows(false, cx);
            cx.emit(ProjectSummaryEvent::FiltersChanged);
            cx.notify();
        }
    }

    /// Sets the summary search query, rebuilds summary rows and notifies listeners.
    pub fn set_search_query(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_query != query {
            self.search_query = query.clone();
            self.search_input.update(cx, |input, cx| {
                input.set_value(query, window, cx);
            });
            self.rebuild_rows(false, cx);
            cx.emit(ProjectSummaryEvent::FiltersChanged);
            cx.notify();
        }
    }

    /// Returns the ordered `(project_ix, key)` targets currently matching the summary view's
    /// active message filters (status filter, locale filter and search query).
    pub fn filtered_message_targets(&self) -> Vec<(Option<usize>, String)> {
        let Some(summary) = self.summary.as_ref() else {
            return Vec::new();
        };
        let rows_owned;
        let rows: &[SummaryRow] = if self.active_tab == SummaryTab::Messages {
            &self.cached_rows
        } else {
            let groups = self
                .workspace_agg
                .as_ref()
                .map(|a| a.groups.as_slice())
                .unwrap_or(&[]);
            rows_owned = build_summary_rows_with_groups(
                summary,
                &self.source_locale,
                groups,
                self.filter,
                &self.locale_filters,
                &self.search_query,
            );
            &rows_owned.rows
        };
        rows.iter()
            .filter_map(|row| match row {
                SummaryRow::MessageItem { item_ix, .. } => {
                    let item = summary.items.get(*item_ix)?;
                    let (proj_ix, _) = self.item_project_context(*item_ix);
                    Some((proj_ix, item.key.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Switches between the `Messages` and `Documents` tabs (ignored if no documents exist).
    pub fn set_active_tab(&mut self, tab: SummaryTab, window: &mut Window, cx: &mut Context<Self>) {
        let next = if tab == SummaryTab::Documents && !self.cached_doc_stats.has_documents {
            SummaryTab::Messages
        } else {
            tab
        };
        if self.active_tab == next {
            return;
        }
        self.active_tab = next;
        let placeholder = match next {
            SummaryTab::Messages => t(keys::SUMMARY_SEARCH_PLACEHOLDER),
            SummaryTab::Documents => t(keys::SUMMARY_DOCUMENTS_SEARCH_PLACEHOLDER),
        };
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
        self.rebuild_rows(true, cx);
        cx.notify();
    }

    fn clamp_scroll_offset(&self, offset: ListOffset) -> Option<ListOffset> {
        let len = self.list_state.item_count();
        if len == 0 {
            return None;
        }
        Some(if offset.item_ix < len {
            offset
        } else {
            ListOffset {
                item_ix: len - 1,
                offset_in_item: px(0.),
            }
        })
    }

    /// Returns the current logical scroll offset of the summary list.
    pub fn scroll_offset(&self) -> ListOffset {
        self.pending_scroll_restore
            .unwrap_or_else(|| self.list_state.logical_scroll_top())
    }

    /// Scrolls the summary list to `offset` (used by tests and programmatic navigation).
    pub fn scroll_to_offset(&mut self, offset: ListOffset) {
        self.pending_scroll_restore = None;
        self.last_emitted_scroll = offset;
        self.list_state.scroll_to(offset);
    }

    /// Schedules restoring `offset` once summary rows are populated and laid out (surviving
    /// async startup compilation).
    pub fn restore_scroll_offset(&mut self, offset: ListOffset) {
        self.pending_scroll_restore = Some(offset);
        self.last_emitted_scroll = offset;
        if let Some(clamped) = self.clamp_scroll_offset(offset) {
            self.list_state.scroll_to(clamped);
        }
    }

    /// Sets whether an active Protected glossary (project, workspace or global) applies to this scope.
    pub fn set_has_protected_glossary(&mut self, has_protected: bool) {
        self.has_protected_glossary = has_protected;
    }

    /// Synchronizes metadata and the latest cached [`ProjectStatusSummary`] into this view.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_project(
        &mut self,
        project_name: String,
        project_root: PathBuf,
        source_format: SourceFormat,
        source_locale: String,
        target_count: usize,
        compile_status: CompileStatus,
        summary: Option<ProjectStatusSummary>,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll_memory.switch_to(
            SummaryScrollKey::Project(project_root.clone()),
            &self.list_state,
        );
        self.project_name = project_name;
        self.project_root = project_root;
        self.source_format = source_format;
        self.source_locale = source_locale;
        self.target_count = target_count;
        self.compile_status = compile_status;
        self.summary = summary.map(Arc::new);
        self.workspace_agg = None;

        self.reset_or_prune_filters(reset_filters, window, cx);
        self.rebuild_rows(reset_filters, cx);
        if let Some(target) = self.pending_scroll_restore
            && let Some(clamped) = self.clamp_scroll_offset(target)
        {
            self.list_state.scroll_to(clamped);
            self.scroll_memory.save_active(&self.list_state);
        } else {
            self.scroll_memory.restore_active(&self.list_state);
        }
        cx.notify();
    }

    /// Synchronizes a cumulative workspace overview across all member projects.
    pub fn sync_workspace(
        &mut self,
        workspace_name: String,
        workspace_root: PathBuf,
        slices: Vec<WorkspaceProjectSlice>,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll_memory.switch_to(
            SummaryScrollKey::Workspace(workspace_root.clone()),
            &self.list_state,
        );
        self.project_name = workspace_name;
        self.project_root = workspace_root;
        self.source_format = SourceFormat::default();
        self.source_locale = String::new();
        self.target_count = slices.iter().map(|s| s.target_count).sum();
        self.compile_status = aggregate_compile_status(&slices);

        let (summary, agg) = aggregate_workspace_slices(&slices);
        self.summary = summary.map(Arc::new);
        self.workspace_agg = agg;

        self.reset_or_prune_filters(reset_filters, window, cx);
        self.rebuild_rows(reset_filters, cx);
        if let Some(target) = self.pending_scroll_restore
            && let Some(clamped) = self.clamp_scroll_offset(target)
        {
            self.list_state.scroll_to(clamped);
            self.scroll_memory.save_active(&self.list_state);
        } else {
            self.scroll_memory.restore_active(&self.list_state);
        }
        cx.notify();
    }

    fn reset_or_prune_filters(
        &mut self,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if reset_filters {
            self.filter = SummaryFilter::All;
            self.doc_filter = DocumentSummaryFilter::All;
            self.locale_filters.clear();
            self.locale_filter_anchor = None;
            if !self.search_query.is_empty() {
                self.search_query.clear();
                self.search_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                });
            }
        } else if !self.locale_filters.is_empty() {
            let summary_ref = self.summary.as_ref();
            self.locale_filters.retain(|active_loc| {
                summary_ref.is_some_and(|s| {
                    s.locales.iter().any(|l| l.locale == *active_loc)
                        || s.documents.locales.iter().any(|l| l.locale == *active_loc)
                })
            });
            if let Some(ref anchor) = self.locale_filter_anchor
                && !self.locale_filters.contains(anchor)
            {
                self.locale_filter_anchor = self.locale_filters.last().cloned();
            }
        }

        // Refresh cached document entries & stats and fall back to Messages if no documents exist.
        if let Some(ref summary) = self.summary {
            let (entries, stats) = if let Some(ref agg) = self.workspace_agg {
                let stats = compute_document_summary_stats(
                    &summary.documents,
                    &agg.doc_entries,
                    agg.overall_documents_completion_pct,
                );
                (agg.doc_entries.clone(), stats)
            } else {
                let entries = build_document_entries_from_summary(None, &summary.documents);
                let stats = compute_document_summary_stats(&summary.documents, &entries, None);
                (entries, stats)
            };
            self.cached_doc_entries = entries;
            self.cached_doc_stats = stats;
        } else {
            self.cached_doc_entries.clear();
            self.cached_doc_stats = DocumentSummaryStats::default();
        }
        if !self.cached_doc_stats.has_documents && self.active_tab == SummaryTab::Documents {
            self.active_tab = SummaryTab::Messages;
            self.search_input.update(cx, |input, cx| {
                input.set_placeholder(t(keys::SUMMARY_SEARCH_PLACEHOLDER), window, cx);
            });
        }
    }

    fn rebuild_rows(&mut self, reset_scroll: bool, cx: &App) {
        let old_len = self.cached_rows.len();
        let Some(summary) = self.summary.as_ref() else {
            self.cached_rows.clear();
            self.cached_visible_locales.clear();
            self.cached_visible_doc_locales.clear();
            self.cached_issues_count = 0;
            self.list_state.reset(0);
            return;
        };

        let groups = self
            .workspace_agg
            .as_ref()
            .map(|a| a.groups.as_slice())
            .unwrap_or(&[]);

        match self.active_tab {
            SummaryTab::Messages => {
                let built = build_summary_rows_with_groups(
                    summary,
                    &self.source_locale,
                    groups,
                    self.filter,
                    &self.locale_filters,
                    &self.search_query,
                );
                self.cached_visible_locales = built.visible_locales;
                self.cached_issues_count = built.issues_count;
                self.cached_rows = built.rows;
            }
            SummaryTab::Documents => {
                let built = build_document_summary_rows(
                    &summary.documents,
                    &self.cached_doc_entries,
                    groups,
                    self.doc_filter,
                    &self.locale_filters,
                    &self.search_query,
                );
                self.cached_visible_doc_locales = built.visible_locales;
                self.cached_rows = built.rows;
            }
        }

        let new_len = self.cached_rows.len();
        if reset_scroll || old_len < PREFIX_ROW_COUNT {
            self.list_state
                .reset_with_uniform_height(new_len, px(ESTIMATED_ROW_HEIGHT_PX));
            // Keep the search input row alive for keyboard interaction even when scrolled out of view.
            let search_focus = self.search_input.focus_handle(cx);
            self.list_state.splice_focusable(3..4, [Some(search_focus)]);
        } else {
            self.list_state.remeasure_items(0..PREFIX_ROW_COUNT);
            self.list_state
                .splice(PREFIX_ROW_COUNT..old_len, new_len - PREFIX_ROW_COUNT);
        }
        self.prune_selection_to_visible();
    }

    fn on_search_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change) {
            let next = state.read(cx).value().to_string();
            if self.search_query != next {
                self.search_query = next;
                self.rebuild_rows(false, cx);
                cx.emit(ProjectSummaryEvent::FiltersChanged);
                cx.notify();
            }
        }
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_query.clear();
        self.search_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.rebuild_rows(false, cx);
        cx.emit(ProjectSummaryEvent::FiltersChanged);
        cx.notify();
    }

    fn format_span_for(root: &Path, span: &SpanInfo) -> Option<String> {
        let file = span.file.as_ref()?;
        let rel = file.strip_prefix(root).unwrap_or(file.as_path());
        let mut out = rel.display().to_string();
        if let Some(line) = span.line {
            out.push_str(&format!(":{line}"));
        }
        Some(out)
    }

    fn item_project_context(&self, item_ix: usize) -> (Option<usize>, &Path) {
        if let Some(agg) = self.workspace_agg.as_ref()
            && let Some(&group_ix) = agg.item_group_ix.get(item_ix)
            && let Some(group) = agg.groups.get(group_ix)
        {
            return (Some(group.project_ix), &group.project_root);
        }
        (None, &self.project_root)
    }

    fn dup_project_context(&self, dup_ix: usize) -> (Option<usize>, &Path, Option<&str>) {
        if let Some(agg) = self.workspace_agg.as_ref()
            && let Some(&group_ix) = agg.dup_group_ix.get(dup_ix)
            && let Some(group) = agg.groups.get(group_ix)
        {
            return (
                Some(group.project_ix),
                &group.project_root,
                Some(&group.project_name),
            );
        }
        (None, &self.project_root, None)
    }

    fn extra_project_context(&self, extra_ix: usize) -> (Option<usize>, &Path, Option<&str>) {
        if let Some(agg) = self.workspace_agg.as_ref()
            && let Some(&group_ix) = agg.extra_group_ix.get(extra_ix)
            && let Some(group) = agg.groups.get(group_ix)
        {
            return (
                Some(group.project_ix),
                &group.project_root,
                Some(&group.project_name),
            );
        }
        (None, &self.project_root, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_stat_tile(
        &self,
        id: &'static str,
        accessibility_id: &'static str,
        label: String,
        value: String,
        tooltip_text: String,
        accent: Option<gpui_kit::Hsla>,
        filter_target: Option<SummaryFilter>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_selected = filter_target.is_some_and(|f| self.filter == f);
        let border_col = if is_selected {
            cx.theme().primary
        } else {
            cx.theme().border
        };
        let value_col = accent.unwrap_or(cx.theme().foreground);
        let aria = format!("{label}: {value}");

        v_flex()
            .id(id)
            .accessibility_id(accessibility_id)
            .aria_label(aria)
            .tooltip(text_tooltip(tooltip_text))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .flex_1()
            .min_w(px(116.))
            .px_3()
            .py_2()
            .gap_0p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(border_col)
            .bg(if is_selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().secondary.opacity(0.35)
            })
            .when_some(filter_target, |tile, target| {
                tile.cursor_pointer()
                    .hover(|s| s.border_color(cx.theme().primary.opacity(0.65)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = if this.filter == target {
                            SummaryFilter::All
                        } else {
                            target
                        };
                        this.rebuild_rows(false, cx);
                        cx.emit(ProjectSummaryEvent::FiltersChanged);
                        cx.notify();
                    }))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .text_color(value_col)
                    .child(value),
            )
    }

    fn render_locale_row(
        &self,
        ix: usize,
        loc: &LocaleStatusSummary,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_selected = self.locale_filters.contains(&loc.locale);
        let pct = loc.completion_percent();
        let locale_owned = loc.locale.clone();
        let bar_color = if loc.duplicate_count > 0 || loc.missing_count > 0 {
            cx.theme().danger
        } else if loc.untranslated_count > 0 || loc.extra_count > 0 {
            cx.theme().warning
        } else {
            cx.theme().success
        };

        let locale_tip = tf(
            keys::TOOLTIP_SUMMARY_LOCALE_ROW,
            &[("locale", loc.locale.as_str().into())],
        );

        h_flex()
            .id(("summary-locale-row", ix))
            .test_support()
            .accessibility_id(format!("summary.locale.{}", loc.locale))
            .aria_label(locale_tip.clone())
            .tooltip(text_tooltip(locale_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .w_full()
            .px_3()
            .py_2()
            .gap_3()
            .items_center()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(if is_selected {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if is_selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().background
            })
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.35)))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.handle_locale_row_click(locale_owned.clone(), event.modifiers(), false, cx);
            }))
            .child(
                div()
                    .w(px(72.))
                    .flex_shrink_0()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(if loc.is_source {
                        tf(
                            keys::SUMMARY_SOURCE_LOCALE_BADGE,
                            &[("locale", loc.locale.as_str().into())],
                        )
                    } else {
                        loc.locale.clone()
                    }),
            )
            .when(!loc.is_source, |row| {
                row.child(
                    h_flex()
                        .w(px(140.))
                        .flex_shrink_0()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .h(px(6.))
                                .rounded_full()
                                .bg(cx.theme().secondary)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui_kit::relative(f32::from(pct) / 100.0))
                                        .bg(bar_color),
                                ),
                        )
                        .child(
                            div()
                                .w(px(34.))
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("{pct}%")),
                        ),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_1p5()
                    .items_center()
                    .when(!loc.is_source, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_TRANSLATED,
                                &[("count", loc.translated_count.into())],
                            ),
                            cx.theme().success,
                            cx,
                        ))
                    })
                    .when(loc.untranslated_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_UNTRANSLATED,
                                &[("count", loc.untranslated_count.into())],
                            ),
                            cx.theme().warning,
                            cx,
                        ))
                    })
                    .when(loc.missing_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_MISSING,
                                &[("count", loc.missing_count.into())],
                            ),
                            cx.theme().danger,
                            cx,
                        ))
                    })
                    .when(loc.duplicate_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_DUPLICATES,
                                &[("count", loc.duplicate_count.into())],
                            ),
                            cx.theme().danger,
                            cx,
                        ))
                    })
                    .when(loc.extra_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_EXTRA,
                                &[("count", loc.extra_count.into())],
                            ),
                            cx.theme().warning,
                            cx,
                        ))
                    }),
            )
    }

    fn render_item_row(
        &self,
        ix: usize,
        item: &MessageStatusEntry,
        is_first: bool,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (project_ix, project_root) = self.item_project_context(ix);
        let source_span = item.source_span.clone();
        let source_loc_label = Self::format_span_for(project_root, &item.source_span);
        let source_dup_span = item.source_duplicates.first().cloned();

        let visible_locales: Vec<(String, polyglot_lib::LocaleItemStatus)> =
            if !self.locale_filters.is_empty() {
                item.locales
                    .iter()
                    .filter(|(k, _)| self.locale_filters.contains(k))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            } else {
                item.locales
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            };

        let source_dup_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_SOURCE_DUPLICATE,
            &[("key", item.key.as_str().into())],
        );

        let card_border = cx.theme().border;
        let radius = cx.theme().radius;

        let row_preview_key = item.key.clone();
        let menu_source_span = source_span.clone();
        let menu_key = item.key.clone();
        let menu_source_preview = item.source_preview.clone();
        let summary_view = cx.entity().clone();
        let (display_preview, is_source_fallback) =
            display_preview_for_locale(item, self.active_locale_filter());
        let display_preview = display_preview.to_string();

        let is_selected = self.is_message_selected(project_ix, &item.key);

        h_flex()
            .id(("summary-item-row", ix))
            .accessibility_id(format!("summary.item.{ix}"))
            .aria_label(item.key.clone())
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(if is_last {
                card_border
            } else {
                card_border.opacity(0.6)
            })
            .when(is_first, |row| {
                row.border_t_1().border_color(card_border).rounded_t(radius)
            })
            .when(is_last, |row| row.rounded_b(radius))
            .when(is_selected, |row| {
                row.bg(cx.theme().primary.opacity(0.12))
                    .hover(|s| s.bg(cx.theme().primary.opacity(0.18)))
            })
            .when(!is_selected, |row| {
                row.hover(|s| s.bg(cx.theme().secondary.opacity(0.28)))
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.handle_message_row_click(
                    project_ix,
                    row_preview_key.clone(),
                    event.modifiers(),
                    window,
                    cx,
                );
            }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .id(("summary-item-key", ix))
                                    .accessibility_id(format!("summary.item.{ix}.key"))
                                    .aria_label(item.key.clone())
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .truncate()
                                            .child(SharedString::from(item.key.clone())),
                                    )
                                    .when_some(source_loc_label, |row, loc_text| {
                                        row.child(
                                            div()
                                                .font_family(cx.theme().mono_font_family.clone())
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .flex_shrink_0()
                                                .child(SharedString::from(loc_text)),
                                        )
                                    })
                                    .when(self.has_message_note(project_ix, &item.key), |row| {
                                        row.child(
                                            div()
                                                .id(("summary-item-note-icon", ix))
                                                .accessibility_id(format!(
                                                    "summary.item.{ix}.has-notes"
                                                ))
                                                .aria_label(t(keys::TOOLTIP_SUMMARY_HAS_NOTES))
                                                .tooltip(text_tooltip(t(
                                                    keys::TOOLTIP_SUMMARY_HAS_NOTES,
                                                )))
                                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                .flex_shrink_0()
                                                .child(
                                                    Icon::new(IconName::MessageSquareText)
                                                        .size_3p5()
                                                        .text_color(cx.theme().info),
                                                ),
                                        )
                                    }),
                            )
                            .when_some(source_dup_span, |row, dup_span| {
                                row.child(
                                    div()
                                        .id(("summary-item-src-dup", ix))
                                        .accessibility_id(format!(
                                            "summary.item.{ix}.source-duplicate"
                                        ))
                                        .aria_label(source_dup_tip.clone())
                                        .tooltip(text_tooltip(source_dup_tip))
                                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(ProjectSummaryEvent::JumpToSpan {
                                                project_ix,
                                                span: dup_span.clone(),
                                            });
                                        }))
                                        .child(status_chip(
                                            t(keys::SUMMARY_BADGE_DUPLICATE),
                                            cx.theme().danger,
                                            cx,
                                        )),
                                )
                            }),
                    )
                    .when(!display_preview.is_empty(), |col| {
                        col.child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(if is_source_fallback {
                                    cx.theme().muted_foreground
                                } else {
                                    cx.theme().foreground
                                })
                                .truncate()
                                .child(SharedString::from(display_preview)),
                        )
                    })
                    .when(!visible_locales.is_empty(), |col| {
                        let fallback_span = item.source_span.clone();
                        let item_key = item.key.clone();
                        col.child(h_flex().flex_wrap().gap_1p5().pt_0p5().children(
                            visible_locales.into_iter().enumerate().map(
                                move |(loc_ix, (loc_code, loc_status))| {
                                    let badge = MessageStatusBadge::from(&loc_status.state);
                                    let (label, color) =
                                        summary_locale_badge_style(badge, &loc_code, cx);
                                    let (tip, jump_span) = match &loc_status.state {
                                        LocaleItemState::Translated {
                                            span, identical, ..
                                        } => (
                                            tf(
                                                if *identical {
                                                    keys::TOOLTIP_SUMMARY_JUMP_LOCALE_IDENTICAL
                                                } else {
                                                    keys::TOOLTIP_SUMMARY_JUMP_LOCALE_TRANSLATED
                                                },
                                                &[
                                                    ("locale", loc_code.as_str().into()),
                                                    ("key", item_key.as_str().into()),
                                                ],
                                            ),
                                            span.clone(),
                                        ),
                                        LocaleItemState::Protected { span, .. } => (
                                            tf(
                                                keys::TOOLTIP_SUMMARY_JUMP_LOCALE_PROTECTED,
                                                &[
                                                    ("locale", loc_code.as_str().into()),
                                                    ("key", item_key.as_str().into()),
                                                ],
                                            ),
                                            span.clone(),
                                        ),
                                        LocaleItemState::Stale { span, .. } => (
                                            tf(
                                                keys::TOOLTIP_SUMMARY_JUMP_LOCALE_NEEDS_UPDATE,
                                                &[
                                                    ("locale", loc_code.as_str().into()),
                                                    ("key", item_key.as_str().into()),
                                                ],
                                            ),
                                            span.clone(),
                                        ),
                                        LocaleItemState::Untranslated { span, .. } => (
                                            tf(
                                                keys::TOOLTIP_SUMMARY_JUMP_LOCALE_UNTRANSLATED,
                                                &[
                                                    ("locale", loc_code.as_str().into()),
                                                    ("key", item_key.as_str().into()),
                                                ],
                                            ),
                                            span.clone(),
                                        ),
                                        LocaleItemState::Missing => (
                                            tf(
                                                keys::TOOLTIP_SUMMARY_JUMP_LOCALE_MISSING,
                                                &[
                                                    ("locale", loc_code.as_str().into()),
                                                    ("key", item_key.as_str().into()),
                                                ],
                                            ),
                                            fallback_span.clone(),
                                        ),
                                    };
                                    let dup_span = loc_status.duplicates.first().cloned();
                                    let loc_dup_tip = tf(
                                        keys::TOOLTIP_SUMMARY_JUMP_LOCALE_DUPLICATE,
                                        &[
                                            ("locale", loc_code.as_str().into()),
                                            ("key", item_key.as_str().into()),
                                        ],
                                    );

                                    let is_identical_approved = loc_status.state.is_identical();
                                    let is_stale_entry = loc_status.state.is_stale();
                                    let can_accept_identical = loc_status.state.is_untranslated()
                                        && loc_status
                                            .preview
                                            .as_deref()
                                            .is_some_and(|p| !p.trim().is_empty());
                                    let chip_view = cx.entity().clone();
                                    let chip_key = item_key.clone();
                                    let chip_loc = loc_code.clone();
                                    let chip_jump_span = jump_span.clone();

                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .child(
                                            div()
                                                .id(("summary-item-loc", ix * 1024 + loc_ix))
                                                .accessibility_id(format!(
                                                    "summary.item.{ix}.locale.{loc_code}"
                                                ))
                                                .aria_label(tip.clone())
                                                .tooltip(text_tooltip(tip))
                                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.emit(ProjectSummaryEvent::JumpToSpan {
                                                        project_ix,
                                                        span: jump_span.clone(),
                                                    });
                                                }))
                                                .context_menu(move |menu, _window, _cx| {
                                                    build_summary_locale_chip_context_menu(
                                                        menu,
                                                        chip_view.clone(),
                                                        project_ix,
                                                        chip_key.clone(),
                                                        chip_loc.clone(),
                                                        chip_jump_span.clone(),
                                                        can_accept_identical,
                                                        is_identical_approved,
                                                        is_stale_entry,
                                                    )
                                                })
                                                .child(status_chip(label, color, cx)),
                                        )
                                        .when_some(dup_span, |wrap, d_span| {
                                            wrap.child(self.render_duplicate_badge(
                                                ix,
                                                loc_ix,
                                                project_ix,
                                                &loc_code,
                                                loc_dup_tip,
                                                d_span,
                                                cx,
                                            ))
                                        })
                                },
                            ),
                        ))
                    }),
            )
            .context_menu(move |menu, _window, cx| {
                let is_multi_selected = {
                    let view = summary_view.read(cx);
                    view.selected_message_count() > 1
                        && view.is_message_selected(project_ix, &menu_key)
                };
                if is_multi_selected {
                    return build_multi_select_context_menu(menu, summary_view.clone());
                }

                let view_preview = summary_view.clone();
                let key_preview = menu_key.clone();
                let view_goto = summary_view.clone();
                let span_goto = menu_source_span.clone();
                let view_history = summary_view.clone();
                let key_history = menu_key.clone();
                let view_dnt = summary_view.clone();
                let key_dnt = menu_key.clone();
                let preview_dnt = menu_source_preview.clone();
                let view_delete = summary_view.clone();
                let key_delete = menu_key.clone();
                menu.item(
                    PopupMenuItem::new(t(keys::SUMMARY_CTX_EDIT_MESSAGE))
                        .icon(IconName::Pencil)
                        .on_click(move |_, _window, cx| {
                            view_preview.update(cx, |_, cx| {
                                cx.emit(ProjectSummaryEvent::EditMessage {
                                    project_ix,
                                    key: key_preview.clone(),
                                });
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(t(keys::SUMMARY_CTX_GO_TO_MESSAGE))
                        .icon(IconName::FileText)
                        .on_click(move |_, _window, cx| {
                            view_goto.update(cx, |_, cx| {
                                cx.emit(ProjectSummaryEvent::GoToMessageInFile {
                                    project_ix,
                                    span: span_goto.clone(),
                                });
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(t(keys::CTX_SHOW_MESSAGE_HISTORY))
                        .icon(IconName::Undo2)
                        .on_click(move |_, _window, cx| {
                            view_history.update(cx, |_, cx| {
                                cx.emit(ProjectSummaryEvent::ShowMessageHistory {
                                    project_ix,
                                    key: key_history.clone(),
                                    locale: None,
                                });
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(t(keys::SUMMARY_CTX_DO_NOT_TRANSLATE))
                        .icon(IconName::Lock)
                        .on_click(move |_, _window, cx| {
                            view_dnt.update(cx, |_, cx| {
                                cx.emit(ProjectSummaryEvent::DoNotTranslate {
                                    project_ix,
                                    key: key_dnt.clone(),
                                    source_preview: preview_dnt.clone(),
                                });
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(t(keys::SUMMARY_CTX_DELETE_MESSAGE))
                        .icon(IconName::Trash)
                        .danger()
                        .on_click(move |_, _window, cx| {
                            view_delete.update(cx, |_, cx| {
                                cx.emit(ProjectSummaryEvent::DeleteMessage {
                                    project_ix,
                                    key: key_delete.clone(),
                                });
                            });
                        }),
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_duplicate_badge(
        &self,
        ix: usize,
        loc_ix: usize,
        project_ix: Option<usize>,
        loc_code: &str,
        loc_dup_tip: String,
        d_span: SpanInfo,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(("summary-item-loc-dup", ix * 1024 + loc_ix))
            .accessibility_id(format!("summary.item.{ix}.locale.{loc_code}.duplicate"))
            .aria_label(loc_dup_tip.clone())
            .tooltip(text_tooltip(loc_dup_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(ProjectSummaryEvent::JumpToSpan {
                    project_ix,
                    span: d_span.clone(),
                });
            }))
            .child(status_chip(
                t(keys::SUMMARY_BADGE_DUPLICATE),
                cx.theme().danger,
                cx,
            ))
    }

    fn render_extra_row(
        &self,
        ix: usize,
        extra: &ExtraKeyEntry,
        is_first: bool,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (project_ix, project_root, project_name) = self.extra_project_context(ix);
        let project_tag = project_name.map(str::to_owned);
        let span = extra.span.clone();
        let loc_label = Self::format_span_for(project_root, &extra.span);
        let extra_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_EXTRA,
            &[
                ("key", extra.key.as_str().into()),
                ("locale", extra.locale.as_str().into()),
            ],
        );

        let card_border = cx.theme().warning.opacity(0.4);
        let radius = cx.theme().radius;

        v_flex()
            .id(("summary-extra-row", ix))
            .accessibility_id(format!("summary.extra.{ix}"))
            .aria_label(extra_tip.clone())
            .tooltip(text_tooltip(extra_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .w_full()
            .px_3()
            .py_2()
            .gap_0p5()
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(card_border)
            .when(is_first, |row| row.border_t_1().rounded_t(radius))
            .when(is_last, |row| row.rounded_b(radius))
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.28)))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ProjectSummaryEvent::JumpToSpan {
                    project_ix,
                    span: span.clone(),
                });
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when_some(project_tag, |row, pname| {
                        row.child(Tag::secondary().small().outline().child(pname))
                    })
                    .child(status_chip(extra.locale.clone(), cx.theme().warning, cx))
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(SharedString::from(extra.key.clone())),
                    )
                    .when_some(loc_label, |row, loc_text| {
                        row.child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .flex_shrink_0()
                                .child(SharedString::from(loc_text)),
                        )
                    }),
            )
            .when(!extra.preview.is_empty(), |col| {
                col.child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(SharedString::from(extra.preview.clone())),
                )
            })
    }

    fn render_duplicate_row(
        &self,
        ix: usize,
        dup: &DuplicateKeyOccurrence,
        is_first: bool,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (project_ix, project_root, project_name) = self.dup_project_context(ix);
        let project_tag = project_name.map(str::to_owned);
        let first_span = dup.first_span.clone();
        let dup_span = dup.duplicate_span.clone();
        let first_loc_str =
            Self::format_span_for(project_root, &dup.first_span).unwrap_or_else(|| "?".to_string());
        let dup_loc_str = Self::format_span_for(project_root, &dup.duplicate_span)
            .unwrap_or_else(|| "?".to_string());

        let first_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_DUP_FIRST,
            &[
                ("key", dup.key.as_str().into()),
                ("location", first_loc_str.as_str().into()),
            ],
        );
        let again_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_DUP_AGAIN,
            &[
                ("key", dup.key.as_str().into()),
                ("location", dup_loc_str.as_str().into()),
            ],
        );

        let card_border = cx.theme().danger.opacity(0.4);
        let radius = cx.theme().radius;

        h_flex()
            .id(("summary-dup-row", ix))
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .flex_wrap()
            .items_center()
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(card_border)
            .when(is_first, |row| row.border_t_1().rounded_t(radius))
            .when(is_last, |row| row.rounded_b(radius))
            .when_some(project_tag, |row, pname| {
                row.child(Tag::secondary().small().outline().child(pname))
            })
            .child(status_chip(dup.locale.clone(), cx.theme().danger, cx))
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(SharedString::from(dup.key.clone())),
            )
            .child(
                div()
                    .id(("summary-dup-first", ix))
                    .accessibility_id(format!("summary.duplicate.{ix}.first"))
                    .aria_label(first_tip.clone())
                    .tooltip(text_tooltip(first_tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .cursor_pointer()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .hover(|s| s.text_color(cx.theme().primary))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectSummaryEvent::JumpToSpan {
                            project_ix,
                            span: first_span.clone(),
                        });
                    }))
                    .child(tf(
                        keys::SUMMARY_DUPLICATE_FIRST,
                        &[("location", first_loc_str.as_str().into())],
                    )),
            )
            .child(
                div()
                    .id(("summary-dup-again", ix))
                    .accessibility_id(format!("summary.duplicate.{ix}.again"))
                    .aria_label(again_tip.clone())
                    .tooltip(text_tooltip(again_tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .cursor_pointer()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .hover(|s| s.text_color(cx.theme().primary))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectSummaryEvent::JumpToSpan {
                            project_ix,
                            span: dup_span.clone(),
                        });
                    }))
                    .child(tf(
                        keys::SUMMARY_DUPLICATE_AGAIN,
                        &[("location", dup_loc_str.as_str().into())],
                    )),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_filter_pill(
        &self,
        id: &'static str,
        accessibility_id: &'static str,
        target: SummaryFilter,
        label: String,
        tooltip_text: String,
        count: Option<usize>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.filter == target;
        let text = match count {
            Some(c) if c > 0 => format!("{label} ({c})"),
            _ => label,
        };
        with_tooltip(
            SharedString::from(format!("summary-filter-tip-{id}")),
            tooltip_text,
            Button::new(id)
                .accessibility_id(accessibility_id)
                .xsmall()
                .map(|btn| if active { btn.primary() } else { btn.outline() })
                .label(text)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = target;
                    this.rebuild_rows(false, cx);
                    cx.emit(ProjectSummaryEvent::FiltersChanged);
                    cx.notify();
                })),
        )
    }
    fn render_virtual_row(
        &mut self,
        ix: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.cached_rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let Some(summary) = self.summary.clone() else {
            return div().into_any_element();
        };
        let is_very_last = ix + 1 == self.cached_rows.len();

        let inner: AnyElement = match row {
            SummaryRow::Header => self.render_header_row(cx),
            SummaryRow::StatsStrip => {
                if self.active_tab == SummaryTab::Documents {
                    self.render_document_stats_strip(cx)
                } else {
                    self.render_message_stats_strip(&summary, cx)
                }
            }
            SummaryRow::LocalesSection => {
                if self.active_tab == SummaryTab::Documents {
                    self.render_document_locales_section(&summary, cx)
                } else {
                    self.render_message_locales_section(&summary, cx)
                }
            }
            SummaryRow::FilterToolbar => {
                if self.active_tab == SummaryTab::Documents {
                    self.render_document_filter_toolbar(cx)
                } else {
                    self.render_message_filter_toolbar(&summary, cx)
                }
            }
            SummaryRow::DuplicatesHeading { count } => h_flex()
                .w_full()
                .pb_1p5()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().danger)
                        .child(t(keys::SUMMARY_DUPLICATES_HEADING)),
                )
                .child(status_chip(count.to_string(), cx.theme().danger, cx))
                .into_any_element(),
            SummaryRow::DuplicateItem {
                dup_ix,
                is_first,
                is_last,
            } => {
                let Some(dup) = summary.duplicates.get(dup_ix) else {
                    return div().into_any_element();
                };
                div()
                    .w_full()
                    .when(is_last && !is_very_last, |d| d.pb_5())
                    .child(self.render_duplicate_row(dup_ix, dup, is_first, is_last, cx))
                    .into_any_element()
            }
            SummaryRow::ExtrasHeading { count } => h_flex()
                .w_full()
                .pb_1p5()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().warning)
                        .child(t(keys::SUMMARY_EXTRA_HEADING)),
                )
                .child(status_chip(count.to_string(), cx.theme().warning, cx))
                .into_any_element(),
            SummaryRow::ExtraItem {
                extra_ix,
                is_first,
                is_last,
            } => {
                let Some(extra) = summary.extra_items.get(extra_ix) else {
                    return div().into_any_element();
                };
                div()
                    .w_full()
                    .when(is_last && !is_very_last, |d| d.pb_5())
                    .child(self.render_extra_row(extra_ix, extra, is_first, is_last, cx))
                    .into_any_element()
            }
            SummaryRow::MessagesHeading { .. } => h_flex()
                .w_full()
                .pb_1p5()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::SUMMARY_ITEMS_HEADING)),
                )
                .into_any_element(),
            SummaryRow::MessagesEmpty { no_source_messages } => div()
                .w_full()
                .px_3()
                .py_4()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(if no_source_messages {
                    if self.workspace_agg.is_some() {
                        t(keys::SUMMARY_WORKSPACE_NO_MESSAGES)
                    } else {
                        tf(
                            keys::SUMMARY_ITEMS_EMPTY,
                            &[("locale", summary.source_locale.as_str().into())],
                        )
                    }
                } else {
                    t(keys::SUMMARY_ITEMS_NO_MATCH)
                })
                .into_any_element(),
            SummaryRow::ProjectGroupHeading {
                group_ix,
                shown,
                total: _,
                is_first_group,
            } => self.render_project_group_heading(group_ix, shown, is_first_group, cx),
            SummaryRow::MessageItem {
                item_ix,
                is_first,
                is_last,
                is_group_end,
            } => {
                let Some(item) = summary.items.get(item_ix) else {
                    return div().into_any_element();
                };
                div()
                    .w_full()
                    .when(is_group_end && !is_very_last, |d| d.pb_4())
                    .child(self.render_item_row(item_ix, item, is_first, is_last, cx))
                    .into_any_element()
            }
            SummaryRow::DocumentsHeading { shown, total } => h_flex()
                .w_full()
                .pb_1p5()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child(tf(
                            keys::SUMMARY_DOCUMENTS_HEADING,
                            &[("shown", shown.into()), ("total", total.into())],
                        )),
                )
                .into_any_element(),
            SummaryRow::DocumentsEmpty => div()
                .w_full()
                .px_3()
                .py_4()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::SUMMARY_DOCUMENTS_EMPTY))
                .into_any_element(),
            SummaryRow::DocumentProjectGroupHeading {
                group_ix,
                shown,
                total: _,
                is_first_group,
            } => self.render_project_group_heading(group_ix, shown, is_first_group, cx),
            SummaryRow::DocumentItem {
                doc_ix,
                is_first,
                is_last,
                is_group_end,
            } => {
                let Some(doc) = self.cached_doc_entries.get(doc_ix).cloned() else {
                    return div().into_any_element();
                };
                div()
                    .w_full()
                    .when(is_group_end && !is_very_last, |d| d.pb_4())
                    .child(self.render_document_item_row(doc_ix, &doc, is_first, is_last, cx))
                    .into_any_element()
            }
        };

        div()
            .w_full()
            .px_5()
            .when(is_very_last, |d| d.pb_5())
            .child(inner)
            .into_any_element()
    }

    fn render_message_stats_strip(
        &self,
        summary: &ProjectStatusSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let completion_pct = self
            .workspace_agg
            .as_ref()
            .map(|a| a.overall_completion_pct)
            .unwrap_or_else(|| summary.overall_completion_percent());
        let coverage_text = completion_pct
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "—".to_string());
        let coverage_accent = completion_pct.map(|p| {
            if p == 100 && summary.total_duplicate_keys == 0 && summary.total_extra_keys == 0 {
                cx.theme().success
            } else if p >= 50 {
                cx.theme().warning
            } else {
                cx.theme().danger
            }
        });

        h_flex()
            .w_full()
            .pb_5()
            .flex_wrap()
            .gap_2p5()
            .child(self.render_stat_tile(
                "stat-messages",
                "summary.stat.messages",
                t(keys::SUMMARY_STAT_MESSAGES),
                summary.total_messages.to_string(),
                t(keys::TOOLTIP_SUMMARY_STAT_MESSAGES),
                None,
                Some(SummaryFilter::All),
                cx,
            ))
            .child(self.render_stat_tile(
                "stat-coverage",
                "summary.stat.coverage",
                t(keys::SUMMARY_STAT_COVERAGE),
                coverage_text,
                t(keys::TOOLTIP_SUMMARY_STAT_COVERAGE),
                coverage_accent,
                Some(SummaryFilter::Translated),
                cx,
            ))
            .child(self.render_stat_tile(
                "stat-missing",
                "summary.stat.missing",
                t(keys::SUMMARY_STAT_MISSING),
                summary.total_missing_keys.to_string(),
                t(keys::TOOLTIP_SUMMARY_STAT_MISSING),
                (summary.total_missing_keys > 0).then(|| cx.theme().danger),
                Some(SummaryFilter::Missing),
                cx,
            ))
            .child(self.render_stat_tile(
                "stat-untranslated",
                "summary.stat.untranslated",
                t(keys::SUMMARY_STAT_UNTRANSLATED),
                summary.total_untranslated.to_string(),
                t(keys::TOOLTIP_SUMMARY_STAT_UNTRANSLATED),
                (summary.total_untranslated > 0).then(|| cx.theme().warning),
                Some(SummaryFilter::Untranslated),
                cx,
            ))
            .when(
                summary.total_protected > 0 || self.has_protected_glossary,
                |row| {
                    row.child(self.render_stat_tile(
                        "stat-protected",
                        "summary.stat.protected",
                        t(keys::SUMMARY_STAT_PROTECTED),
                        summary.total_protected.to_string(),
                        t(keys::TOOLTIP_SUMMARY_STAT_PROTECTED),
                        (summary.total_protected > 0).then(|| cx.theme().info),
                        Some(SummaryFilter::Protected),
                        cx,
                    ))
                },
            )
            .child(self.render_stat_tile(
                "stat-duplicates",
                "summary.stat.duplicates",
                t(keys::SUMMARY_STAT_DUPLICATES),
                summary.total_duplicate_keys.to_string(),
                t(keys::TOOLTIP_SUMMARY_STAT_DUPLICATES),
                (summary.total_duplicate_keys > 0).then(|| cx.theme().danger),
                Some(SummaryFilter::Duplicates),
                cx,
            ))
            .child(self.render_stat_tile(
                "stat-extra",
                "summary.stat.extra",
                t(keys::SUMMARY_STAT_EXTRA),
                summary.total_extra_keys.to_string(),
                t(keys::TOOLTIP_SUMMARY_STAT_EXTRA),
                (summary.total_extra_keys > 0).then(|| cx.theme().warning),
                Some(SummaryFilter::Extra),
                cx,
            ))
            .into_any_element()
    }

    fn render_message_locales_section(
        &self,
        summary: &ProjectStatusSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut section = v_flex()
            .w_full()
            .when(self.locales_expanded, |col| col.pb_5())
            .when(!self.locales_expanded, |col| col.pb_3())
            .gap_2()
            .child(self.render_locales_heading_row(cx));
        if !self.locales_expanded {
            return section.into_any_element();
        }
        section = section.child(if self.cached_visible_locales.is_empty() {
            h_flex()
                .w_full()
                .px_3()
                .py_2p5()
                .gap_3()
                .items_center()
                .justify_between()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::SUMMARY_NO_TARGET_LOCALES)),
                )
                .when(self.workspace_agg.is_none(), |row| {
                    row.child(with_tooltip(
                        "summary-configure-locales-tip",
                        t(keys::TOOLTIP_SUMMARY_CONFIGURE_LOCALES),
                        Button::new("summary-configure-locales-btn")
                            .accessibility_id("summary.configure-locales")
                            .xsmall()
                            .outline()
                            .icon(IconName::Settings2)
                            .label(t(keys::SUMMARY_ADD_LOCALES_BTN))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ProjectSummaryEvent::OpenConfig);
                            })),
                    ))
                })
                .into_any_element()
        } else {
            v_flex()
                .w_full()
                .gap_1p5()
                .children(self.cached_visible_locales.iter().enumerate().filter_map(
                    |(row_ix, &loc_ix)| {
                        summary
                            .locales
                            .get(loc_ix)
                            .map(|loc| self.render_locale_row(row_ix, loc, cx))
                    },
                ))
                .into_any_element()
        });
        section.into_any_element()
    }

    fn render_message_filter_toolbar(
        &self,
        summary: &ProjectStatusSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let issues_count = self.cached_issues_count;
        v_flex()
            .w_full()
            .pb_5()
            .gap_2()
            .child(self.render_search_and_locale_clear_row(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_1p5()
                    .child(self.render_filter_pill(
                        "filter-all",
                        "summary.filter.all",
                        SummaryFilter::All,
                        t(keys::SUMMARY_FILTER_ALL),
                        t(keys::TOOLTIP_SUMMARY_FILTER_ALL),
                        Some(summary.total_messages),
                        cx,
                    ))
                    .child(self.render_filter_pill(
                        "filter-issues",
                        "summary.filter.issues",
                        SummaryFilter::Issues,
                        t(keys::SUMMARY_FILTER_ISSUES),
                        t(keys::TOOLTIP_SUMMARY_FILTER_ISSUES),
                        Some(issues_count),
                        cx,
                    ))
                    .child(self.render_filter_pill(
                        "filter-missing",
                        "summary.filter.missing",
                        SummaryFilter::Missing,
                        t(keys::SUMMARY_FILTER_MISSING),
                        t(keys::TOOLTIP_SUMMARY_FILTER_MISSING),
                        Some(summary.total_missing_keys),
                        cx,
                    ))
                    .child(self.render_filter_pill(
                        "filter-untranslated",
                        "summary.filter.untranslated",
                        SummaryFilter::Untranslated,
                        t(keys::SUMMARY_FILTER_UNTRANSLATED),
                        t(keys::TOOLTIP_SUMMARY_FILTER_UNTRANSLATED),
                        Some(summary.total_untranslated),
                        cx,
                    ))
                    .child(self.render_filter_pill(
                        "filter-needs-update",
                        "summary.filter.needs-update",
                        SummaryFilter::NeedsUpdate,
                        t(keys::SUMMARY_FILTER_NEEDS_UPDATE),
                        t(keys::TOOLTIP_SUMMARY_FILTER_NEEDS_UPDATE),
                        Some(summary.total_stale),
                        cx,
                    ))
                    .child(self.render_filter_pill(
                        "filter-protected",
                        "summary.filter.protected",
                        SummaryFilter::Protected,
                        t(keys::SUMMARY_FILTER_PROTECTED),
                        t(keys::TOOLTIP_SUMMARY_FILTER_PROTECTED),
                        Some(summary.total_protected),
                        cx,
                    ))
                    .child(self.render_filter_pill(
                        "filter-duplicates",
                        "summary.filter.duplicates",
                        SummaryFilter::Duplicates,
                        t(keys::SUMMARY_FILTER_DUPLICATES),
                        t(keys::TOOLTIP_SUMMARY_FILTER_DUPLICATES),
                        Some(summary.total_duplicate_keys),
                        cx,
                    ))
                    .child(self.render_filter_pill(
                        "filter-extra",
                        "summary.filter.extra",
                        SummaryFilter::Extra,
                        t(keys::SUMMARY_FILTER_EXTRA),
                        t(keys::TOOLTIP_SUMMARY_FILTER_EXTRA),
                        Some(summary.total_extra_keys),
                        cx,
                    ))
                    .child(self.render_filter_pill(
                        "filter-translated",
                        "summary.filter.translated",
                        SummaryFilter::Translated,
                        t(keys::SUMMARY_FILTER_TRANSLATED),
                        t(keys::TOOLTIP_SUMMARY_FILTER_TRANSLATED),
                        None,
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn render_locales_heading_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle_tip = t(keys::TOOLTIP_SUMMARY_LOCALES_TOGGLE);
        let chevron = if self.locales_expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .id("summary-locales-toggle")
                    .test_support()
                    .accessibility_id("summary.locales.toggle")
                    .aria_label(toggle_tip.clone())
                    .tooltip(text_tooltip(toggle_tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .items_center()
                    .gap_1()
                    .rounded(cx.theme().radius)
                    .cursor_pointer()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .hover(|s| s.text_color(cx.theme().foreground))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_locales_expanded(cx);
                    }))
                    .child(Icon::new(chevron).size_3p5())
                    .child(t(keys::SUMMARY_LOCALES_HEADING)),
            )
            .when(!self.locale_filters.is_empty(), |row| {
                let clear_label = t(keys::SUMMARY_LOCALE_FILTER_CLEAR);
                let clear_tip = t(keys::TOOLTIP_SUMMARY_LOCALE_FILTER_CLEAR);
                row.child(with_tooltip(
                    "summary-clear-locale-filter-tip",
                    clear_tip,
                    Button::new("summary-clear-locale-filter")
                        .accessibility_id("summary.locale-filter.clear")
                        .accessibility_label(clear_label.clone())
                        .link()
                        .xsmall()
                        .label(clear_label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_locale_filters(cx);
                        })),
                ))
            })
    }

    fn render_search_and_locale_clear_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_search = !self.search_query.is_empty();
        h_flex().w_full().gap_2().items_center().child(
            div()
                .id("summary-search-wrap")
                .flex_1()
                .min_w_0()
                .tooltip(text_tooltip(t(keys::TOOLTIP_SUMMARY_SEARCH)))
                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                .child(
                    Input::new(&self.search_input)
                        .accessibility_id("summary.search")
                        .aria_label(t(keys::TOOLTIP_SUMMARY_SEARCH))
                        .small()
                        .suffix(if has_search {
                            with_tooltip(
                                "summary-search-clear-tip",
                                t(keys::TOOLTIP_SUMMARY_SEARCH_CLEAR),
                                Button::new("summary-search-clear-btn")
                                    .accessibility_id("summary.search.clear")
                                    .accessibility_label(t(keys::TOOLTIP_SUMMARY_SEARCH_CLEAR))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::X)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.clear_search(window, cx);
                                    })),
                            )
                            .into_any_element()
                        } else {
                            div().into_any_element()
                        }),
                ),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_document_stat_tile(
        &self,
        id: &'static str,
        accessibility_id: &'static str,
        label: String,
        value: String,
        tooltip_text: String,
        accent: Option<gpui_kit::Hsla>,
        filter_target: DocumentSummaryFilter,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_selected = self.doc_filter == filter_target;
        let border_col = if is_selected {
            cx.theme().primary
        } else {
            cx.theme().border
        };
        let value_col = accent.unwrap_or(cx.theme().foreground);
        let aria = format!("{label}: {value}");

        v_flex()
            .id(id)
            .accessibility_id(accessibility_id)
            .aria_label(aria)
            .tooltip(text_tooltip(tooltip_text))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .flex_1()
            .min_w(px(116.))
            .px_3()
            .py_2()
            .gap_0p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(border_col)
            .bg(if is_selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().secondary.opacity(0.35)
            })
            .cursor_pointer()
            .hover(|s| s.border_color(cx.theme().primary.opacity(0.65)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.doc_filter = if this.doc_filter == filter_target {
                    DocumentSummaryFilter::All
                } else {
                    filter_target
                };
                this.rebuild_rows(false, cx);
                cx.notify();
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .text_color(value_col)
                    .child(value),
            )
    }

    fn render_document_stats_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        let st = &self.cached_doc_stats;
        let coverage_text = st
            .overall_completion_pct
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "—".to_string());
        let untranslated_total = st.total_untranslated + st.total_missing + st.total_stale;
        let coverage_accent = st.overall_completion_pct.map(|p| {
            if p == 100 && untranslated_total == 0 {
                cx.theme().success
            } else if p >= 50 {
                cx.theme().warning
            } else {
                cx.theme().danger
            }
        });

        h_flex()
            .w_full()
            .pb_5()
            .flex_wrap()
            .gap_2p5()
            .child(self.render_document_stat_tile(
                "stat-doc-coverage",
                "summary.doc.stat.coverage",
                t(keys::SUMMARY_STAT_COVERAGE),
                coverage_text,
                t(keys::TOOLTIP_SUMMARY_STAT_COVERAGE),
                coverage_accent,
                DocumentSummaryFilter::Translated,
                cx,
            ))
            .child(self.render_document_stat_tile(
                "stat-doc-untranslated",
                "summary.doc.stat.untranslated",
                t(keys::SUMMARY_STAT_UNTRANSLATED),
                untranslated_total.to_string(),
                t(keys::TOOLTIP_SUMMARY_STAT_UNTRANSLATED),
                (untranslated_total > 0).then(|| cx.theme().warning),
                DocumentSummaryFilter::Issues,
                cx,
            ))
            .into_any_element()
    }

    fn render_document_locales_section(
        &self,
        summary: &ProjectStatusSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut section = v_flex()
            .w_full()
            .when(self.locales_expanded, |col| col.pb_5())
            .when(!self.locales_expanded, |col| col.pb_3())
            .gap_2()
            .child(self.render_locales_heading_row(cx));
        if !self.locales_expanded {
            return section.into_any_element();
        }
        section = section.child(if self.cached_visible_doc_locales.is_empty() {
            div()
                .w_full()
                .px_3()
                .py_2p5()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::SUMMARY_NO_TARGET_LOCALES))
                .into_any_element()
        } else {
            v_flex()
                .w_full()
                .gap_1p5()
                .children(
                    self.cached_visible_doc_locales
                        .iter()
                        .enumerate()
                        .filter_map(|(row_ix, &loc_ix)| {
                            summary
                                .documents
                                .locales
                                .get(loc_ix)
                                .map(|loc| self.render_document_locale_row(row_ix, loc, cx))
                        }),
                )
                .into_any_element()
        });
        section.into_any_element()
    }

    fn render_document_locale_row(
        &self,
        ix: usize,
        loc: &LocaleDocumentStatusSummary,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_selected = self.locale_filters.contains(&loc.locale);
        let pct = loc.completion_percent();
        let locale_owned = loc.locale.clone();
        let bar_color = if loc.missing_count > 0 {
            cx.theme().danger
        } else if loc.stale_count > 0 || loc.untranslated_count > 0 || loc.extra_count > 0 {
            cx.theme().warning
        } else {
            cx.theme().success
        };
        let locale_tip = tf(
            keys::TOOLTIP_SUMMARY_LOCALE_ROW,
            &[("locale", loc.locale.as_str().into())],
        );

        h_flex()
            .id(("summary-doc-locale-row", ix))
            .accessibility_id(format!("summary.doc.locale.{}", loc.locale))
            .aria_label(locale_tip.clone())
            .tooltip(text_tooltip(locale_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .w_full()
            .px_3()
            .py_2()
            .gap_3()
            .items_center()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(if is_selected {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if is_selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().background
            })
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.35)))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.handle_locale_row_click(locale_owned.clone(), event.modifiers(), true, cx);
            }))
            .child(
                div()
                    .w(px(72.))
                    .flex_shrink_0()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(loc.locale.clone()),
            )
            .child(
                h_flex()
                    .w(px(140.))
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .h(px(6.))
                            .rounded_full()
                            .bg(cx.theme().secondary)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui_kit::relative(f32::from(pct) / 100.0))
                                    .bg(bar_color),
                            ),
                    )
                    .child(
                        div()
                            .w(px(34.))
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{pct}%")),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_1p5()
                    .items_center()
                    .child(status_chip(
                        tf(
                            keys::SUMMARY_LOCALE_TRANSLATED,
                            &[("count", loc.translated_count.into())],
                        ),
                        cx.theme().success,
                        cx,
                    ))
                    .when(loc.stale_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_STALE,
                                &[("count", loc.stale_count.into())],
                            ),
                            cx.theme().warning,
                            cx,
                        ))
                    })
                    .when(loc.untranslated_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_UNTRANSLATED,
                                &[("count", loc.untranslated_count.into())],
                            ),
                            cx.theme().warning,
                            cx,
                        ))
                    })
                    .when(loc.missing_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_MISSING,
                                &[("count", loc.missing_count.into())],
                            ),
                            cx.theme().danger,
                            cx,
                        ))
                    })
                    .when(loc.extra_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_EXTRA,
                                &[("count", loc.extra_count.into())],
                            ),
                            cx.theme().warning,
                            cx,
                        ))
                    }),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_document_filter_pill(
        &self,
        id: &'static str,
        accessibility_id: &'static str,
        target: DocumentSummaryFilter,
        label: String,
        tooltip_text: String,
        count: Option<usize>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.doc_filter == target;
        let text = match count {
            Some(c) if c > 0 => format!("{label} ({c})"),
            _ => label,
        };
        with_tooltip(
            SharedString::from(format!("summary-doc-filter-tip-{id}")),
            tooltip_text,
            Button::new(id)
                .accessibility_id(accessibility_id)
                .xsmall()
                .map(|btn| if active { btn.primary() } else { btn.outline() })
                .label(text)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.doc_filter = target;
                    this.rebuild_rows(false, cx);
                    cx.notify();
                })),
        )
    }

    fn render_document_filter_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let st = &self.cached_doc_stats;
        v_flex()
            .w_full()
            .pb_5()
            .gap_2()
            .child(self.render_search_and_locale_clear_row(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_1p5()
                    .child(self.render_document_filter_pill(
                        "doc-filter-all",
                        "summary.doc.filter.all",
                        DocumentSummaryFilter::All,
                        t(keys::SUMMARY_FILTER_ALL),
                        t(keys::TOOLTIP_SUMMARY_FILTER_ALL),
                        Some(self.cached_doc_entries.len()),
                        cx,
                    ))
                    .child(self.render_document_filter_pill(
                        "doc-filter-issues",
                        "summary.doc.filter.issues",
                        DocumentSummaryFilter::Issues,
                        t(keys::SUMMARY_FILTER_ISSUES),
                        t(keys::TOOLTIP_SUMMARY_FILTER_ISSUES),
                        Some(st.issues_count),
                        cx,
                    ))
                    .child(self.render_document_filter_pill(
                        "doc-filter-missing",
                        "summary.doc.filter.missing",
                        DocumentSummaryFilter::Missing,
                        t(keys::SUMMARY_FILTER_MISSING),
                        t(keys::TOOLTIP_SUMMARY_FILTER_MISSING),
                        Some(st.total_missing),
                        cx,
                    ))
                    .child(self.render_document_filter_pill(
                        "doc-filter-untranslated",
                        "summary.doc.filter.untranslated",
                        DocumentSummaryFilter::Untranslated,
                        t(keys::SUMMARY_FILTER_UNTRANSLATED),
                        t(keys::TOOLTIP_SUMMARY_FILTER_UNTRANSLATED),
                        Some(st.total_untranslated),
                        cx,
                    ))
                    .child(self.render_document_filter_pill(
                        "doc-filter-stale",
                        "summary.doc.filter.stale",
                        DocumentSummaryFilter::Stale,
                        t(keys::SUMMARY_FILTER_STALE),
                        t(keys::TOOLTIP_SUMMARY_FILTER_STALE),
                        Some(st.total_stale),
                        cx,
                    ))
                    .child(self.render_document_filter_pill(
                        "doc-filter-extra",
                        "summary.doc.filter.extra",
                        DocumentSummaryFilter::Extra,
                        t(keys::SUMMARY_FILTER_EXTRA),
                        t(keys::TOOLTIP_SUMMARY_FILTER_EXTRA),
                        Some(st.total_extra),
                        cx,
                    ))
                    .child(self.render_document_filter_pill(
                        "doc-filter-translated",
                        "summary.doc.filter.translated",
                        DocumentSummaryFilter::Translated,
                        t(keys::SUMMARY_FILTER_TRANSLATED),
                        t(keys::TOOLTIP_SUMMARY_FILTER_TRANSLATED),
                        None,
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn render_document_item_row(
        &self,
        ix: usize,
        doc: &DocumentRowEntry,
        is_first: bool,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let project_ix = doc.project_ix;
        let open_locale = if doc.is_extra_only {
            doc.locales
                .keys()
                .next()
                .cloned()
                .unwrap_or_else(|| doc.source_locale.clone())
        } else {
            doc.source_locale.clone()
        };
        let row_rel = doc.rel_path.clone();
        let ctx_summary_view = cx.entity().clone();
        let ctx_open_locale = open_locale.clone();
        let ctx_rel_path = doc.rel_path.clone();
        let row_tip = tf(
            keys::TOOLTIP_SUMMARY_DOC_OPEN_SOURCE,
            &[("path", doc.rel_path.as_str().into())],
        );

        let visible_locales: Vec<(String, DocumentItemStatus)> = doc
            .locales
            .iter()
            .filter(|(loc, _)| self.locale_filters.is_empty() || self.locale_filters.contains(loc))
            .map(|(l, s)| (l.clone(), s.clone()))
            .collect();

        div()
            .id(("summary-doc-item", ix))
            .accessibility_id(format!("summary.doc.item.{ix}"))
            .aria_label(row_tip.clone())
            .tooltip(text_tooltip(row_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .w_full()
            .px_3()
            .py_2p5()
            .bg(cx.theme().background)
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .when(is_first, |d| {
                d.border_t_1()
                    .rounded_tl(cx.theme().radius)
                    .rounded_tr(cx.theme().radius)
            })
            .when(is_last, |d| {
                d.rounded_bl(cx.theme().radius)
                    .rounded_br(cx.theme().radius)
            })
            .border_color(cx.theme().border)
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.3)))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ProjectSummaryEvent::OpenDocument {
                    project_ix,
                    locale: open_locale.clone(),
                    rel_path: row_rel.clone(),
                });
            }))
            .child(
                v_flex()
                    .w_full()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(IconName::FileText)
                                    .size_3p5()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(SharedString::from(doc.rel_path.clone())),
                            )
                            .child(
                                Tag::secondary()
                                    .xsmall()
                                    .outline()
                                    .child(doc.format.display_name()),
                            )
                            .when(self.has_document_note(project_ix, &doc.rel_path), |row| {
                                row.child(
                                    div()
                                        .id(("summary-doc-item-note-icon", ix))
                                        .accessibility_id(format!(
                                            "summary.doc.item.{ix}.has-notes"
                                        ))
                                        .aria_label(t(keys::TOOLTIP_SUMMARY_HAS_NOTES))
                                        .tooltip(text_tooltip(t(keys::TOOLTIP_SUMMARY_HAS_NOTES)))
                                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                        .flex_shrink_0()
                                        .child(
                                            Icon::new(IconName::MessageSquareText)
                                                .size_3p5()
                                                .text_color(cx.theme().info),
                                        ),
                                )
                            }),
                    )
                    .when(!visible_locales.is_empty(), |col| {
                        let doc_rel = doc.rel_path.clone();
                        let src_loc = doc.source_locale.clone();
                        col.child(h_flex().flex_wrap().gap_1p5().pt_0p5().children(
                            visible_locales.into_iter().enumerate().map(
                                move |(loc_ix, (loc_code, item_st))| {
                                    let (label, color, target_loc) = match item_st.state {
                                        DocumentItemState::Translated => (
                                            tf(
                                                keys::SUMMARY_BADGE_TRANSLATED,
                                                &[("locale", loc_code.as_str().into())],
                                            ),
                                            cx.theme().success,
                                            loc_code.clone(),
                                        ),
                                        DocumentItemState::Stale => (
                                            tf(
                                                keys::SUMMARY_BADGE_STALE,
                                                &[("locale", loc_code.as_str().into())],
                                            ),
                                            cx.theme().warning,
                                            loc_code.clone(),
                                        ),
                                        DocumentItemState::Untranslated => (
                                            tf(
                                                keys::SUMMARY_BADGE_UNTRANSLATED,
                                                &[("locale", loc_code.as_str().into())],
                                            ),
                                            cx.theme().warning,
                                            loc_code.clone(),
                                        ),
                                        DocumentItemState::Missing => (
                                            tf(
                                                keys::SUMMARY_BADGE_MISSING,
                                                &[("locale", loc_code.as_str().into())],
                                            ),
                                            cx.theme().danger,
                                            src_loc.clone(),
                                        ),
                                        DocumentItemState::Extra => (
                                            tf(
                                                keys::SUMMARY_BADGE_EXTRA,
                                                &[("locale", loc_code.as_str().into())],
                                            ),
                                            cx.theme().warning,
                                            loc_code.clone(),
                                        ),
                                    };
                                    let mut tip = tf(
                                        keys::TOOLTIP_SUMMARY_DOC_OPEN_LOCALE,
                                        &[
                                            ("locale", loc_code.as_str().into()),
                                            ("path", doc_rel.as_str().into()),
                                        ],
                                    );
                                    if let Some(ts) = item_st.updated_at {
                                        let ts_str = format_history_timestamp(ts);
                                        let origin_str = item_st
                                            .origin
                                            .map(TranslationOrigin::as_str)
                                            .unwrap_or("import");
                                        tip.push_str(" — ");
                                        tip.push_str(&tf(
                                            keys::TOOLTIP_SUMMARY_DOC_LAST_TRANSLATED,
                                            &[
                                                ("timestamp", ts_str.into()),
                                                ("origin", origin_str.into()),
                                            ],
                                        ));
                                    }
                                    let rel_for_click = doc_rel.clone();
                                    let is_stale = item_st.state == DocumentItemState::Stale;
                                    let summary_view = cx.entity().clone();
                                    let rel_for_ctx = doc_rel.clone();
                                    let loc_for_ctx = loc_code.clone();
                                    let chip = div()
                                        .id(("summary-doc-item-loc", ix * 1024 + loc_ix))
                                        .accessibility_id(format!(
                                            "summary.doc.item.{ix}.locale.{loc_code}"
                                        ))
                                        .aria_label(tip.clone())
                                        .tooltip(text_tooltip(tip))
                                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(ProjectSummaryEvent::OpenDocument {
                                                project_ix,
                                                locale: target_loc.clone(),
                                                rel_path: rel_for_click.clone(),
                                            });
                                        }))
                                        .child(status_chip(label, color, cx));
                                    wrap_stale_doc_chip_context_menu(
                                        chip,
                                        is_stale,
                                        summary_view,
                                        project_ix,
                                        loc_for_ctx,
                                        rel_for_ctx,
                                    )
                                },
                            ),
                        ))
                    }),
            )
            .context_menu(move |menu, _window, _cx| {
                build_summary_doc_row_context_menu(
                    menu,
                    ctx_summary_view.clone(),
                    project_ix,
                    ctx_open_locale.clone(),
                    ctx_rel_path.clone(),
                )
            })
    }

    fn render_header_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_compiling = self.compile_status == CompileStatus::Compiling;
        let is_workspace = self.workspace_agg.is_some();

        let left = if let Some(agg) = self.workspace_agg.as_ref() {
            let projects_badge = tf(
                keys::SUMMARY_WORKSPACE_PROJECTS_COUNT,
                &[("count", agg.project_count.into())],
            );
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(IconName::Boxes)
                        .size_4()
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_base()
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(SharedString::from(self.project_name.clone())),
                )
                .child(Tag::secondary().small().outline().child(projects_badge))
        } else {
            let source_badge = tf(
                keys::SUMMARY_SOURCE_LOCALE_BADGE,
                &[("locale", self.source_locale.as_str().into())],
            );
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(IconName::Languages)
                        .size_4()
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_base()
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(SharedString::from(self.project_name.clone())),
                )
                .child(Tag::secondary().small().outline().child(source_badge))
        };

        let config_tip = if is_workspace {
            t(keys::TOOLTIP_SUMMARY_WORKSPACE_CONFIG)
        } else {
            t(keys::TOOLTIP_SUMMARY_PROJECT_CONFIG)
        };
        let config_a11y_id = if is_workspace {
            "summary.workspace.configuration"
        } else {
            "summary.project.configuration"
        };

        let right = h_flex()
            .items_center()
            .gap_2()
            .when(is_compiling, |row| {
                row.child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(Spinner::new().xsmall().color(cx.theme().primary))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t(keys::STATUS_COMPILING)),
                        ),
                )
            })
            .child(with_tooltip(
                "summary-config-tip",
                config_tip,
                Button::new("summary-config-btn")
                    .accessibility_id(config_a11y_id)
                    .accessibility_label(t(keys::SUMMARY_WORKSPACE_CONFIG_BTN))
                    .small()
                    .outline()
                    .icon(IconName::FileCog)
                    .label(t(keys::SUMMARY_WORKSPACE_CONFIG_BTN))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if is_workspace {
                            cx.emit(ProjectSummaryEvent::OpenWorkspaceConfig);
                        } else {
                            cx.emit(ProjectSummaryEvent::OpenConfig);
                        }
                    })),
            ));

        let top_bar = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .flex_wrap()
            .child(left)
            .child(right);

        let show_tabs = self.cached_doc_stats.has_documents;
        let msg_count = self.summary.as_ref().map_or(0, |s| s.total_messages);
        let doc_count = self.cached_doc_entries.len();
        let selected_tab_ix = match self.active_tab {
            SummaryTab::Messages => 0,
            SummaryTab::Documents => 1,
        };

        v_flex()
            .w_full()
            .pt_5()
            .pb_5()
            .gap_3()
            .child(top_bar)
            .when(show_tabs, |col| {
                col.child(
                    TabBar::new("summary-unit-tabs")
                        .underline()
                        .small()
                        .selected_index(selected_tab_ix)
                        .on_click(cx.listener(|this, ix: &usize, window, cx| {
                            let tab = if *ix == 1 {
                                SummaryTab::Documents
                            } else {
                                SummaryTab::Messages
                            };
                            this.set_active_tab(tab, window, cx);
                        }))
                        .child(
                            Tab::new()
                                .accessibility_id("summary.tab.messages")
                                .label(tf(
                                    keys::SUMMARY_TAB_MESSAGES,
                                    &[("count", msg_count.into())],
                                )),
                        )
                        .child(
                            Tab::new()
                                .accessibility_id("summary.tab.documents")
                                .label(tf(
                                    keys::SUMMARY_TAB_DOCUMENTS,
                                    &[("count", doc_count.into())],
                                )),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_project_group_heading(
        &self,
        group_ix: usize,
        shown: usize,
        is_first_group: bool,
        cx: &App,
    ) -> AnyElement {
        let Some(group) = self
            .workspace_agg
            .as_ref()
            .and_then(|a| a.groups.get(group_ix))
        else {
            return div().into_any_element();
        };
        let source_badge = tf(
            keys::SUMMARY_SOURCE_LOCALE_BADGE,
            &[("locale", group.source_locale.as_str().into())],
        );

        h_flex()
            .w_full()
            .when(!is_first_group, |d| d.pt_1())
            .pb_1p5()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::Languages)
                            .size_3p5()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(SharedString::from(group.project_name.clone())),
                    )
                    .when(!group.source_locale.is_empty(), |row| {
                        row.child(Tag::secondary().small().outline().child(source_badge))
                    }),
            )
            .child(Tag::secondary().small().child(shown.to_string()))
            .into_any_element()
    }
}

#[doc(hidden)]
pub fn aggregate_compile_status(slices: &[WorkspaceProjectSlice]) -> CompileStatus {
    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;
    let mut any_compiling = false;
    let mut any_dirty = false;
    let mut any_needs_setup = false;

    for slice in slices {
        match slice.compile_status {
            CompileStatus::Errors(n) => total_errors += n,
            CompileStatus::Warnings(n) => total_warnings += n,
            CompileStatus::Compiling => any_compiling = true,
            CompileStatus::Dirty => any_dirty = true,
            CompileStatus::NeedsSetup => any_needs_setup = true,
            CompileStatus::UpToDate | CompileStatus::NoProject => {}
        }
    }

    if any_compiling {
        CompileStatus::Compiling
    } else if total_errors > 0 {
        CompileStatus::Errors(total_errors)
    } else if total_warnings > 0 {
        CompileStatus::Warnings(total_warnings)
    } else if any_dirty {
        CompileStatus::Dirty
    } else if any_needs_setup {
        CompileStatus::NeedsSetup
    } else if slices.is_empty() {
        CompileStatus::NoProject
    } else {
        CompileStatus::UpToDate
    }
}

fn merge_locale_summary(
    by_locale: &mut BTreeMap<String, LocaleStatusSummary>,
    loc: &LocaleStatusSummary,
) {
    let entry = by_locale
        .entry(loc.locale.clone())
        .or_insert_with(|| LocaleStatusSummary {
            locale: loc.locale.clone(),
            is_source: loc.is_source,
            total_source_keys: 0,
            translated_count: 0,
            protected_count: 0,
            untranslated_count: 0,
            stale_count: 0,
            missing_count: 0,
            duplicate_count: 0,
            extra_count: 0,
            missing_keys: Vec::new(),
            untranslated_keys: Vec::new(),
            stale_keys: Vec::new(),
            duplicate_keys: Vec::new(),
            extra_keys: Vec::new(),
        });
    // If a locale is a target locale in any member project, show it in the breakdown.
    if !loc.is_source {
        entry.is_source = false;
    }
    entry.total_source_keys += loc.total_source_keys;
    entry.translated_count += loc.translated_count;
    entry.protected_count += loc.protected_count;
    entry.untranslated_count += loc.untranslated_count;
    entry.stale_count += loc.stale_count;
    entry.missing_count += loc.missing_count;
    entry.duplicate_count += loc.duplicate_count;
    entry.extra_count += loc.extra_count;
    entry.missing_keys.extend(loc.missing_keys.iter().cloned());
    entry
        .untranslated_keys
        .extend(loc.untranslated_keys.iter().cloned());
    entry.stale_keys.extend(loc.stale_keys.iter().cloned());
    entry
        .duplicate_keys
        .extend(loc.duplicate_keys.iter().cloned());
    entry.extra_keys.extend(loc.extra_keys.iter().cloned());
}

#[doc(hidden)]
pub fn aggregate_workspace_slices(
    slices: &[WorkspaceProjectSlice],
) -> (Option<ProjectStatusSummary>, Option<WorkspaceAggregation>) {
    let any_loaded = slices.iter().any(|s| s.summary.is_some());
    if !any_loaded && !slices.is_empty() {
        return (None, None);
    }

    let mut total_messages = 0usize;
    let mut total_translated = 0usize;
    let mut total_protected = 0usize;
    let mut total_missing_keys = 0usize;
    let mut total_untranslated = 0usize;
    let mut total_stale = 0usize;
    let mut total_duplicate_keys = 0usize;
    let mut total_extra_keys = 0usize;
    let mut total_target_slots = 0usize;
    let mut locales_map: BTreeMap<String, LocaleStatusSummary> = BTreeMap::new();
    let mut doc_locales_map: BTreeMap<String, LocaleDocumentStatusSummary> = BTreeMap::new();
    let mut total_source_documents = 0usize;
    let mut total_doc_translated = 0usize;
    let mut total_doc_target_slots = 0usize;
    let mut target_locales_set: Vec<String> = Vec::new();
    let mut items = Vec::new();
    let mut extra_items = Vec::new();
    let mut duplicates = Vec::new();
    let mut doc_entries = Vec::new();
    let mut groups = Vec::with_capacity(slices.len());
    let mut item_group_ix = Vec::new();
    let mut dup_group_ix = Vec::new();
    let mut extra_group_ix = Vec::new();

    for slice in slices {
        let group_ix = groups.len();
        let item_start = items.len();
        let doc_start = doc_entries.len();
        if let Some(ref s) = slice.summary {
            total_messages += s.total_messages;
            total_translated += s.total_translated;
            total_protected += s.total_protected;
            total_missing_keys += s.total_missing_keys;
            total_untranslated += s.total_untranslated;
            total_stale += s.total_stale;
            total_duplicate_keys += s.total_duplicate_keys;
            total_extra_keys += s.total_extra_keys;
            total_target_slots += s.total_messages * s.target_locales.len();
            for tl in &s.target_locales {
                if !target_locales_set.contains(tl) {
                    target_locales_set.push(tl.clone());
                }
            }
            for loc in &s.locales {
                merge_locale_summary(&mut locales_map, loc);
            }
            total_source_documents += s.documents.total_source_documents;
            for dloc in &s.documents.locales {
                if !dloc.is_source {
                    total_doc_translated += dloc.translated_count;
                    total_doc_target_slots += dloc.total_source_documents;
                }
                merge_document_locale_summary(&mut doc_locales_map, dloc);
            }
            doc_entries.extend(build_document_entries_from_summary(
                Some(slice.project_ix),
                &s.documents,
            ));
            item_group_ix.resize(items.len() + s.items.len(), group_ix);
            items.extend(s.items.iter().cloned());
            dup_group_ix.resize(duplicates.len() + s.duplicates.len(), group_ix);
            duplicates.extend(s.duplicates.iter().cloned());
            extra_group_ix.resize(extra_items.len() + s.extra_items.len(), group_ix);
            extra_items.extend(s.extra_items.iter().cloned());
        }
        let item_end = items.len();
        let doc_end = doc_entries.len();
        groups.push(WorkspaceProjectGroup {
            project_ix: slice.project_ix,
            project_name: slice.project_name.clone(),
            project_root: slice.project_root.clone(),
            source_locale: slice.source_locale.clone(),
            item_range: item_start..item_end,
            doc_range: doc_start..doc_end,
        });
    }

    let overall_completion_pct = ((total_translated + total_protected) * 100)
        .checked_div(total_target_slots)
        .map(|p| p.min(100) as u8);
    let overall_documents_completion_pct = (total_doc_translated * 100)
        .checked_div(total_doc_target_slots)
        .map(|p| p.min(100) as u8);

    let summary = ProjectStatusSummary {
        source_locale: String::new(),
        target_locales: target_locales_set,
        total_messages,
        total_translated,
        total_protected,
        total_missing_keys,
        total_untranslated,
        total_stale,
        total_duplicate_keys,
        total_extra_keys,
        locales: locales_map.into_values().collect(),
        items,
        extra_items,
        duplicates,
        documents: ProjectDocumentsStatusSummary {
            source_locale: String::new(),
            total_source_documents,
            locales: doc_locales_map.into_values().collect(),
        },
    };
    let agg = WorkspaceAggregation {
        project_count: slices.len(),
        overall_completion_pct,
        overall_documents_completion_pct,
        groups,
        item_group_ix,
        dup_group_ix,
        extra_group_ix,
        doc_entries,
    };
    (Some(summary), Some(agg))
}

#[doc(hidden)]
pub struct BuiltSummaryRows {
    pub rows: Vec<SummaryRow>,
    pub visible_locales: Vec<usize>,
    pub issues_count: usize,
}

fn contains_ascii_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    let hay = haystack.as_bytes();
    let ned = needle_lower.as_bytes();
    if ned.len() > hay.len() {
        return false;
    }
    hay.windows(ned.len()).any(|window| {
        window
            .iter()
            .zip(ned)
            .all(|(h, n)| h.to_ascii_lowercase() == *n)
    })
}

/// Resolves the preview text to display for a summary row given an optional active locale filter.
///
/// Returns `(preview_text, is_source_fallback)`. When `locale_filter` selects a target locale that
/// has a non-empty value for `item`, that locale's text is returned with `is_source_fallback = false`.
/// If the key is missing or empty in the filtered target locale, falls back to `item.source_preview`
/// with `is_source_fallback = true`.
#[doc(hidden)]
pub fn display_preview_for_locale<'a>(
    item: &'a MessageStatusEntry,
    locale_filter: Option<&str>,
) -> (&'a str, bool) {
    if let Some(loc) = locale_filter
        && let Some(loc_status) = item.locales.get(loc)
    {
        if let Some(preview) = loc_status.preview.as_deref().filter(|s| !s.is_empty()) {
            return (preview, false);
        }
        return (item.source_preview.as_str(), true);
    }
    (item.source_preview.as_str(), false)
}

fn item_matches_filters(
    item: &MessageStatusEntry,
    source_locale: &str,
    filter: SummaryFilter,
    locale_filters: &[String],
    query_lower: &str,
) -> bool {
    if !query_lower.is_empty() {
        let locale_preview_matches = locale_filters.iter().any(|loc| {
            item.locales
                .get(loc)
                .and_then(|s| s.preview.as_deref())
                .is_some_and(|p| contains_ascii_ignore_case(p, query_lower))
        });
        if !contains_ascii_ignore_case(&item.key, query_lower)
            && !contains_ascii_ignore_case(&item.source_preview, query_lower)
            && !locale_preview_matches
        {
            return false;
        }
    }

    let source_dup = (locale_filters.is_empty()
        || locale_filters.iter().any(|l| l == source_locale))
        && !item.source_duplicates.is_empty();

    let check_locales = |pred: &dyn Fn(&polyglot_lib::LocaleItemStatus) -> bool| -> bool {
        if locale_filters.is_empty() {
            item.locales.values().any(pred)
        } else {
            locale_filters
                .iter()
                .filter_map(|loc| item.locales.get(loc))
                .any(pred)
        }
    };

    match filter {
        SummaryFilter::All => true,
        SummaryFilter::Extra => false,
        SummaryFilter::Issues => {
            source_dup
                || check_locales(&|s| {
                    s.state.is_missing()
                        || s.state.is_untranslated()
                        || s.state.is_stale()
                        || !s.duplicates.is_empty()
                })
        }
        SummaryFilter::Missing => check_locales(&|s| s.state.is_missing()),
        SummaryFilter::Untranslated => check_locales(&|s| s.state.is_untranslated()),
        SummaryFilter::NeedsUpdate => check_locales(&|s| s.state.is_stale()),
        SummaryFilter::Protected => item.is_protected || check_locales(&|s| s.state.is_protected()),
        SummaryFilter::Duplicates => source_dup || check_locales(&|s| !s.duplicates.is_empty()),
        SummaryFilter::Translated => {
            if source_dup {
                return false;
            }
            if locale_filters.is_empty() {
                !item.locales.is_empty()
                    && item
                        .locales
                        .values()
                        .all(|s| s.state.is_translated() && s.duplicates.is_empty())
            } else {
                let mut matched_any = false;
                for loc in locale_filters {
                    let Some(s) = item.locales.get(loc) else {
                        continue;
                    };
                    matched_any = true;
                    if !s.state.is_translated() || !s.duplicates.is_empty() {
                        return false;
                    }
                }
                matched_any
            }
        }
    }
}

fn extra_matches_filters(
    extra: &ExtraKeyEntry,
    filter: SummaryFilter,
    locale_filters: &[String],
    query_lower: &str,
) -> bool {
    if !matches!(
        filter,
        SummaryFilter::All | SummaryFilter::Issues | SummaryFilter::Extra
    ) {
        return false;
    }
    if !locale_filters.is_empty() && !locale_filters.contains(&extra.locale) {
        return false;
    }
    query_lower.is_empty()
        || contains_ascii_ignore_case(&extra.key, query_lower)
        || contains_ascii_ignore_case(&extra.preview, query_lower)
        || contains_ascii_ignore_case(&extra.locale, query_lower)
}

fn duplicate_matches_filters(
    dup: &DuplicateKeyOccurrence,
    filter: SummaryFilter,
    locale_filters: &[String],
    query_lower: &str,
) -> bool {
    if !matches!(
        filter,
        SummaryFilter::All | SummaryFilter::Issues | SummaryFilter::Duplicates
    ) {
        return false;
    }
    if !locale_filters.is_empty() && !locale_filters.contains(&dup.locale) {
        return false;
    }
    query_lower.is_empty()
        || contains_ascii_ignore_case(&dup.key, query_lower)
        || contains_ascii_ignore_case(&dup.locale, query_lower)
}

fn push_grouped_message_rows(
    rows: &mut Vec<SummaryRow>,
    summary: &ProjectStatusSummary,
    groups: &[WorkspaceProjectGroup],
    filter: SummaryFilter,
    locale_filters: &[String],
    query_lower: &str,
) {
    let mut per_group: Vec<(usize, Vec<usize>, usize)> = Vec::with_capacity(groups.len());
    let mut total_shown = 0usize;
    for (group_ix, group) in groups.iter().enumerate() {
        let group_matches_name =
            !query_lower.is_empty() && contains_ascii_ignore_case(&group.project_name, query_lower);
        let item_query = if group_matches_name { "" } else { query_lower };
        let matching: Vec<usize> = group
            .item_range
            .clone()
            .filter(|&ix| {
                summary.items.get(ix).is_some_and(|item| {
                    item_matches_filters(
                        item,
                        &group.source_locale,
                        filter,
                        locale_filters,
                        item_query,
                    )
                })
            })
            .collect();
        total_shown += matching.len();
        per_group.push((group_ix, matching, group.item_range.len()));
    }

    rows.push(SummaryRow::MessagesHeading {
        shown: total_shown,
        total: summary.total_messages,
    });
    if summary.items.is_empty() {
        rows.push(SummaryRow::MessagesEmpty {
            no_source_messages: true,
        });
        return;
    }
    if total_shown == 0 {
        rows.push(SummaryRow::MessagesEmpty {
            no_source_messages: false,
        });
        return;
    }

    let mut is_first_group = true;
    for (group_ix, matching, group_total) in per_group {
        if matching.is_empty() {
            continue;
        }
        let len = matching.len();
        rows.push(SummaryRow::ProjectGroupHeading {
            group_ix,
            shown: len,
            total: group_total,
            is_first_group,
        });
        is_first_group = false;
        for (pos, item_ix) in matching.into_iter().enumerate() {
            let is_last = pos + 1 == len;
            rows.push(SummaryRow::MessageItem {
                item_ix,
                is_first: pos == 0,
                is_last,
                is_group_end: is_last,
            });
        }
    }
}

fn push_flat_message_rows(
    rows: &mut Vec<SummaryRow>,
    summary: &ProjectStatusSummary,
    source_locale: &str,
    filter: SummaryFilter,
    locale_filters: &[String],
    query_lower: &str,
) {
    let item_indices: Vec<usize> = summary
        .items
        .iter()
        .enumerate()
        .filter_map(|(ix, item)| {
            item_matches_filters(item, source_locale, filter, locale_filters, query_lower)
                .then_some(ix)
        })
        .collect();
    let shown = item_indices.len();
    rows.push(SummaryRow::MessagesHeading {
        shown,
        total: summary.total_messages,
    });
    if summary.items.is_empty() {
        rows.push(SummaryRow::MessagesEmpty {
            no_source_messages: true,
        });
        return;
    }
    if item_indices.is_empty() {
        rows.push(SummaryRow::MessagesEmpty {
            no_source_messages: false,
        });
        return;
    }
    let len = item_indices.len();
    for (pos, item_ix) in item_indices.into_iter().enumerate() {
        rows.push(SummaryRow::MessageItem {
            item_ix,
            is_first: pos == 0,
            is_last: pos + 1 == len,
            is_group_end: false,
        });
    }
}

#[doc(hidden)]
pub fn build_summary_rows_with_groups(
    summary: &ProjectStatusSummary,
    source_locale: &str,
    groups: &[WorkspaceProjectGroup],
    filter: SummaryFilter,
    locale_filters: &[String],
    search_query: &str,
) -> BuiltSummaryRows {
    let query_lower = search_query.trim().to_ascii_lowercase();

    let visible_locales: Vec<usize> = summary
        .locales
        .iter()
        .enumerate()
        .filter_map(|(ix, l)| (!l.is_source || l.duplicate_count > 0).then_some(ix))
        .collect();

    let issues_count =
        summary.items.iter().filter(|i| i.has_issues()).count() + summary.total_extra_keys;

    let dup_indices: Vec<usize> = summary
        .duplicates
        .iter()
        .enumerate()
        .filter_map(|(ix, d)| {
            duplicate_matches_filters(d, filter, locale_filters, &query_lower).then_some(ix)
        })
        .collect();

    let extra_indices: Vec<usize> = summary
        .extra_items
        .iter()
        .enumerate()
        .filter_map(|(ix, e)| {
            extra_matches_filters(e, filter, locale_filters, &query_lower).then_some(ix)
        })
        .collect();

    let mut rows = Vec::with_capacity(
        PREFIX_ROW_COUNT
            + dup_indices.len()
            + extra_indices.len()
            + summary.items.len()
            + groups.len()
            + 4,
    );
    rows.push(SummaryRow::Header);
    rows.push(SummaryRow::StatsStrip);
    rows.push(SummaryRow::LocalesSection);
    rows.push(SummaryRow::FilterToolbar);

    if !dup_indices.is_empty() {
        let len = dup_indices.len();
        rows.push(SummaryRow::DuplicatesHeading { count: len });
        for (pos, dup_ix) in dup_indices.into_iter().enumerate() {
            rows.push(SummaryRow::DuplicateItem {
                dup_ix,
                is_first: pos == 0,
                is_last: pos + 1 == len,
            });
        }
    }

    if !extra_indices.is_empty() {
        let len = extra_indices.len();
        rows.push(SummaryRow::ExtrasHeading { count: len });
        for (pos, extra_ix) in extra_indices.into_iter().enumerate() {
            rows.push(SummaryRow::ExtraItem {
                extra_ix,
                is_first: pos == 0,
                is_last: pos + 1 == len,
            });
        }
    }

    if filter != SummaryFilter::Extra {
        if !groups.is_empty() {
            push_grouped_message_rows(
                &mut rows,
                summary,
                groups,
                filter,
                locale_filters,
                &query_lower,
            );
        } else {
            push_flat_message_rows(
                &mut rows,
                summary,
                source_locale,
                filter,
                locale_filters,
                &query_lower,
            );
        }
    }

    BuiltSummaryRows {
        rows,
        visible_locales,
        issues_count,
    }
}

fn merge_document_locale_summary(
    by_locale: &mut BTreeMap<String, LocaleDocumentStatusSummary>,
    loc: &LocaleDocumentStatusSummary,
) {
    let entry =
        by_locale
            .entry(loc.locale.clone())
            .or_insert_with(|| LocaleDocumentStatusSummary {
                locale: loc.locale.clone(),
                is_source: loc.is_source,
                ..LocaleDocumentStatusSummary::default()
            });
    if !loc.is_source {
        entry.is_source = false;
    }
    entry.total_source_documents += loc.total_source_documents;
    entry.translated_count += loc.translated_count;
    entry.untranslated_count += loc.untranslated_count;
    entry.stale_count += loc.stale_count;
    entry.missing_count += loc.missing_count;
    entry.extra_count += loc.extra_count;
}

/// Flattens a project's [`ProjectDocumentsStatusSummary`] into per-document rows across target locales.
#[doc(hidden)]
pub fn build_document_entries_from_summary(
    project_ix: Option<usize>,
    docs: &ProjectDocumentsStatusSummary,
) -> Vec<DocumentRowEntry> {
    let mut by_path: BTreeMap<String, DocumentRowEntry> = BTreeMap::new();
    for loc in &docs.locales {
        if loc.is_source {
            for item in &loc.items {
                by_path
                    .entry(item.rel_path.clone())
                    .or_insert_with(|| DocumentRowEntry {
                        project_ix,
                        source_locale: docs.source_locale.clone(),
                        rel_path: item.rel_path.clone(),
                        format: item.format,
                        is_extra_only: false,
                        locales: BTreeMap::new(),
                    });
            }
        }
    }
    for loc in &docs.locales {
        if loc.is_source {
            continue;
        }
        for item in &loc.items {
            let entry = by_path
                .entry(item.rel_path.clone())
                .or_insert_with(|| DocumentRowEntry {
                    project_ix,
                    source_locale: docs.source_locale.clone(),
                    rel_path: item.rel_path.clone(),
                    format: item.format,
                    is_extra_only: item.state == DocumentItemState::Extra,
                    locales: BTreeMap::new(),
                });
            entry.locales.insert(loc.locale.clone(), item.clone());
        }
    }
    by_path.into_values().collect()
}

/// Computes aggregate statistics for the Documents tab.
#[doc(hidden)]
pub fn compute_document_summary_stats(
    docs: &ProjectDocumentsStatusSummary,
    entries: &[DocumentRowEntry],
    workspace_pct_override: Option<u8>,
) -> DocumentSummaryStats {
    let mut total_translated = 0usize;
    let mut total_untranslated = 0usize;
    let mut total_stale = 0usize;
    let mut total_missing = 0usize;
    let mut total_extra = 0usize;
    let mut total_slots = 0usize;
    for loc in &docs.locales {
        if loc.is_source {
            continue;
        }
        total_translated += loc.translated_count;
        total_untranslated += loc.untranslated_count;
        total_stale += loc.stale_count;
        total_missing += loc.missing_count;
        total_extra += loc.extra_count;
        total_slots += loc.total_source_documents;
    }
    let overall_completion_pct = workspace_pct_override.or_else(|| {
        (total_translated * 100)
            .checked_div(total_slots)
            .map(|p| p.min(100) as u8)
    });
    let issues_count = entries
        .iter()
        .filter(|e| document_matches_filters(e, DocumentSummaryFilter::Issues, &[], ""))
        .count();
    let has_documents = docs.total_source_documents > 0 || !entries.is_empty();
    DocumentSummaryStats {
        total_source_documents: docs.total_source_documents,
        total_translated,
        total_untranslated,
        total_stale,
        total_missing,
        total_extra,
        issues_count,
        overall_completion_pct,
        has_documents,
    }
}

fn document_matches_filters(
    doc: &DocumentRowEntry,
    filter: DocumentSummaryFilter,
    locale_filters: &[String],
    query_lower: &str,
) -> bool {
    if !query_lower.is_empty()
        && !contains_ascii_ignore_case(&doc.rel_path, query_lower)
        && !contains_ascii_ignore_case(doc.format.display_name(), query_lower)
    {
        return false;
    }
    let check_locales = |pred: &dyn Fn(&DocumentItemStatus) -> bool| -> bool {
        if locale_filters.is_empty() {
            doc.locales.values().any(pred)
        } else {
            locale_filters
                .iter()
                .filter_map(|loc| doc.locales.get(loc))
                .any(pred)
        }
    };
    match filter {
        DocumentSummaryFilter::All => true,
        DocumentSummaryFilter::Issues => check_locales(&|s| {
            matches!(
                s.state,
                DocumentItemState::Missing
                    | DocumentItemState::Untranslated
                    | DocumentItemState::Stale
                    | DocumentItemState::Extra
            )
        }),
        DocumentSummaryFilter::Missing => check_locales(&|s| s.state == DocumentItemState::Missing),
        DocumentSummaryFilter::Untranslated => {
            check_locales(&|s| s.state == DocumentItemState::Untranslated)
        }
        DocumentSummaryFilter::Stale => check_locales(&|s| s.state == DocumentItemState::Stale),
        DocumentSummaryFilter::Extra => {
            doc.is_extra_only || check_locales(&|s| s.state == DocumentItemState::Extra)
        }
        DocumentSummaryFilter::Translated => {
            if doc.is_extra_only || doc.locales.is_empty() {
                return false;
            }
            if locale_filters.is_empty() {
                doc.locales
                    .values()
                    .all(|s| s.state == DocumentItemState::Translated)
            } else {
                let mut matched_any = false;
                for loc in locale_filters {
                    let Some(s) = doc.locales.get(loc) else {
                        continue;
                    };
                    matched_any = true;
                    if s.state != DocumentItemState::Translated {
                        return false;
                    }
                }
                matched_any
            }
        }
    }
}

/// Builds the virtualized row list for the Documents tab of [`ProjectSummaryView`].
#[doc(hidden)]
pub fn build_document_summary_rows(
    docs: &ProjectDocumentsStatusSummary,
    entries: &[DocumentRowEntry],
    groups: &[WorkspaceProjectGroup],
    filter: DocumentSummaryFilter,
    locale_filters: &[String],
    search_query: &str,
) -> BuiltSummaryRows {
    let query_lower = search_query.trim().to_ascii_lowercase();
    let visible_locales: Vec<usize> = docs
        .locales
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.is_source)
        .map(|(i, _)| i)
        .collect();
    let issues_count = entries
        .iter()
        .filter(|e| document_matches_filters(e, DocumentSummaryFilter::Issues, &[], ""))
        .count();

    let mut rows = vec![
        SummaryRow::Header,
        SummaryRow::StatsStrip,
        SummaryRow::LocalesSection,
        SummaryRow::FilterToolbar,
    ];

    if !groups.is_empty() {
        let mut any_shown = false;
        let mut is_first_group = true;
        for (group_ix, group) in groups.iter().enumerate() {
            let group_total = group.doc_range.len();
            if group_total == 0 {
                continue;
            }
            let matching: Vec<usize> = group
                .doc_range
                .clone()
                .filter(|&doc_ix| {
                    entries.get(doc_ix).is_some_and(|e| {
                        document_matches_filters(e, filter, locale_filters, &query_lower)
                    })
                })
                .collect();
            if matching.is_empty() {
                continue;
            }
            any_shown = true;
            rows.push(SummaryRow::DocumentProjectGroupHeading {
                group_ix,
                shown: matching.len(),
                total: group_total,
                is_first_group,
            });
            is_first_group = false;
            let len = matching.len();
            for (pos, doc_ix) in matching.into_iter().enumerate() {
                rows.push(SummaryRow::DocumentItem {
                    doc_ix,
                    is_first: pos == 0,
                    is_last: pos + 1 == len,
                    is_group_end: pos + 1 == len,
                });
            }
        }
        if !any_shown {
            rows.push(SummaryRow::DocumentsEmpty);
        }
    } else {
        let matching: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| document_matches_filters(e, filter, locale_filters, &query_lower))
            .map(|(ix, _)| ix)
            .collect();
        rows.push(SummaryRow::DocumentsHeading {
            shown: matching.len(),
            total: entries.len(),
        });
        if matching.is_empty() {
            rows.push(SummaryRow::DocumentsEmpty);
        } else {
            let len = matching.len();
            for (pos, doc_ix) in matching.into_iter().enumerate() {
                rows.push(SummaryRow::DocumentItem {
                    doc_ix,
                    is_first: pos == 0,
                    is_last: pos + 1 == len,
                    is_group_end: pos + 1 == len,
                });
            }
        }
    }

    BuiltSummaryRows {
        rows,
        visible_locales,
        issues_count,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_summary_locale_chip_context_menu(
    mut menu: PopupMenu,
    summary_view: Entity<ProjectSummaryView>,
    project_ix: Option<usize>,
    key: String,
    locale: String,
    jump_span: SpanInfo,
    can_accept_identical: bool,
    is_identical_approved: bool,
    is_stale_entry: bool,
) -> PopupMenu {
    if is_stale_entry {
        let v = summary_view.clone();
        let k = key.clone();
        let l = locale.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::SUMMARY_CTX_MARK_UP_TO_DATE))
                .icon(IconName::Check)
                .on_click(move |_, _window, cx| {
                    v.update(cx, |_, cx| {
                        cx.emit(ProjectSummaryEvent::MarkUpToDate {
                            project_ix,
                            key: k.clone(),
                            locale: l.clone(),
                        });
                    });
                }),
        );
    } else if can_accept_identical || is_identical_approved {
        let approved = can_accept_identical;
        let label = if approved {
            t(keys::SUMMARY_CTX_ACCEPT_AS_TRANSLATED)
        } else {
            t(keys::SUMMARY_CTX_MARK_AS_UNTRANSLATED)
        };
        let icon = if approved {
            IconName::Check
        } else {
            IconName::Undo2
        };
        let v = summary_view.clone();
        let k = key.clone();
        let l = locale.clone();
        menu = menu.item(
            PopupMenuItem::new(label)
                .icon(icon)
                .on_click(move |_, _window, cx| {
                    v.update(cx, |_, cx| {
                        cx.emit(ProjectSummaryEvent::SetApprovedIdentical {
                            project_ix,
                            key: k.clone(),
                            locale: l.clone(),
                            approved,
                        });
                    });
                }),
        );
    }
    let v_goto = summary_view.clone();
    menu.item(
        PopupMenuItem::new(t(keys::SUMMARY_CTX_GO_TO_MESSAGE))
            .icon(IconName::FileText)
            .on_click(move |_, _window, cx| {
                v_goto.update(cx, |_, cx| {
                    cx.emit(ProjectSummaryEvent::GoToMessageInFile {
                        project_ix,
                        span: jump_span.clone(),
                    });
                });
            }),
    )
    .item(
        PopupMenuItem::new(t(keys::CTX_SHOW_MESSAGE_HISTORY))
            .icon(IconName::Undo2)
            .on_click(move |_, _window, cx| {
                summary_view.update(cx, |_, cx| {
                    cx.emit(ProjectSummaryEvent::ShowMessageHistory {
                        project_ix,
                        key: key.clone(),
                        locale: Some(locale.clone()),
                    });
                });
            }),
    )
}

fn wrap_stale_doc_chip_context_menu(
    chip: gpui_kit::Stateful<gpui_kit::Div>,
    is_stale: bool,
    summary_view: Entity<ProjectSummaryView>,
    project_ix: Option<usize>,
    locale: String,
    rel_path: String,
) -> AnyElement {
    if is_stale {
        chip.context_menu(move |menu, _window, _cx| {
            build_summary_doc_locale_chip_context_menu(
                menu,
                summary_view.clone(),
                project_ix,
                locale.clone(),
                rel_path.clone(),
            )
        })
        .into_any_element()
    } else {
        chip.into_any_element()
    }
}

fn build_summary_doc_row_context_menu(
    menu: PopupMenu,
    summary_view: Entity<ProjectSummaryView>,
    project_ix: Option<usize>,
    open_locale: String,
    rel_path: String,
) -> PopupMenu {
    let view_edit = summary_view.clone();
    let rel_edit = rel_path.clone();
    let view_history = summary_view.clone();
    let rel_history = rel_path.clone();
    let view_delete = summary_view;
    let rel_delete = rel_path;
    menu.item(
        PopupMenuItem::new(t(keys::SUMMARY_CTX_EDIT_MESSAGE))
            .icon(IconName::Pencil)
            .on_click(move |_, _window, cx| {
                view_edit.update(cx, |_, cx| {
                    cx.emit(ProjectSummaryEvent::OpenDocument {
                        project_ix,
                        locale: open_locale.clone(),
                        rel_path: rel_edit.clone(),
                    });
                });
            }),
    )
    .item(
        PopupMenuItem::new(t(keys::SUMMARY_CTX_SHOW_DOCUMENT_HISTORY))
            .icon(IconName::Undo2)
            .on_click(move |_, _window, cx| {
                view_history.update(cx, |_, cx| {
                    cx.emit(ProjectSummaryEvent::ShowDocumentHistory {
                        project_ix,
                        rel_path: rel_history.clone(),
                        locale: None,
                    });
                });
            }),
    )
    .separator()
    .item(
        PopupMenuItem::new(t(keys::SUMMARY_CTX_DELETE_DOCUMENT))
            .icon(IconName::Trash)
            .danger()
            .on_click(move |_, _window, cx| {
                view_delete.update(cx, |_, cx| {
                    cx.emit(ProjectSummaryEvent::DeleteDocument {
                        project_ix,
                        rel_path: rel_delete.clone(),
                    });
                });
            }),
    )
}

fn build_summary_doc_locale_chip_context_menu(
    menu: PopupMenu,
    summary_view: Entity<ProjectSummaryView>,
    project_ix: Option<usize>,
    locale: String,
    rel_path: String,
) -> PopupMenu {
    menu.item(
        PopupMenuItem::new(t(keys::SUMMARY_CTX_MARK_UP_TO_DATE))
            .icon(IconName::Check)
            .on_click(move |_, _window, cx| {
                summary_view.update(cx, |_, cx| {
                    cx.emit(ProjectSummaryEvent::MarkDocumentUpToDate {
                        project_ix,
                        locale: locale.clone(),
                        rel_path: rel_path.clone(),
                    });
                });
            }),
    )
}

fn build_multi_select_context_menu(
    menu: PopupMenu,
    summary_view: Entity<ProjectSummaryView>,
) -> PopupMenu {
    let view_dnt_many = summary_view.clone();
    let view_del_many = summary_view;
    menu.item(
        PopupMenuItem::new(t(keys::SUMMARY_CTX_DO_NOT_TRANSLATE))
            .icon(IconName::Lock)
            .on_click(move |_, _window, cx| {
                view_dnt_many.update(cx, |this, cx| {
                    let items = this.selected_message_items_with_previews();
                    if !items.is_empty() {
                        cx.emit(ProjectSummaryEvent::DoNotTranslateMany { items });
                    }
                });
            }),
    )
    .separator()
    .item(
        PopupMenuItem::new(t(keys::SUMMARY_CTX_DELETE_MESSAGES))
            .icon(IconName::Trash)
            .danger()
            .on_click(move |_, _window, cx| {
                view_del_many.update(cx, |this, cx| {
                    let items: Vec<(Option<usize>, String)> = this
                        .selected_message_items_with_previews()
                        .into_iter()
                        .map(|(p, k, _)| (p, k))
                        .collect();
                    if !items.is_empty() {
                        cx.emit(ProjectSummaryEvent::DeleteMessages { items });
                    }
                });
            }),
    )
}

impl Render for ProjectSummaryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.summary.is_none() {
            return v_flex()
                .id("project-summary-loading")
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(cx.theme().background)
                .child(Spinner::new().small().color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::SUMMARY_LOADING)),
                )
                .into_any_element();
        }

        let view = cx.entity().clone();
        if let Some(target) = self.pending_scroll_restore
            && let Some(clamped) = self.clamp_scroll_offset(target)
        {
            self.list_state.scroll_to(clamped);
            self.last_emitted_scroll = clamped;
            self.scroll_memory.save_active(&self.list_state);
            let weak = cx.entity().downgrade();
            window.defer(cx, move |_, cx| {
                let _ = weak.update(cx, |this, _| {
                    this.pending_scroll_restore = None;
                });
            });
        }
        div()
            .id("project-summary-scroll")
            .accessibility_id("summary.scroll")
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_key_down))
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                if !this
                    .search_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                    && this.active_tab == SummaryTab::Messages
                {
                    this.select_all_visible_messages(cx);
                }
            }))
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .child(
                list(self.list_state.clone(), move |ix, window, cx| {
                    view.update(cx, |this, cx| this.render_virtual_row(ix, window, cx))
                })
                .size_full(),
            )
            .vertical_scrollbar(&self.list_state)
            .into_any_element()
    }
}

/// Resolves a [`SpanInfo`] file path against `project_root`, handling absolute paths,
/// project-relative paths, and already-prefixed relative paths (e.g. workspace members
/// opened from a relative path).
pub fn resolve_span_path(project_root: &Path, span: &SpanInfo) -> Option<PathBuf> {
    let file = span.file.as_ref()?;
    if file.is_absolute() {
        return Some(file.clone());
    }
    let joined = project_root.join(file);
    if joined.is_file() {
        return Some(joined);
    }
    if file.is_file() {
        return Some(file.clone());
    }
    Some(joined)
}
