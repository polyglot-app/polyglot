//! Right-hand History & Time Travel sidebar operating at the locale or glossary level.

use crate::config_editor::LocaleOption;
use crate::i18n::{keys, t};
use crate::{PanelTitleBar, text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Focusable as _,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list,
    px,
};
use polyglot_lib::{
    GlossaryHistoryItem, HistoryChangeAction, HistoryItemKind, LocaleHistoryItem,
    format_history_timestamp,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Vertical overdraw (in pixels) pre-rendered above and below the visible viewport.
const LIST_OVERDRAW_PX: f32 = 300.0;

/// Number of rows from the end of the loaded list at which scroll-triggered pagination fires.
const LOAD_MORE_LOOKAHEAD: usize = 6;

const ALL_LOCALES_SENTINEL: &str = "";

#[derive(Clone)]
enum HistoryLocaleOption {
    All,
    Locale(LocaleOption),
}

impl SelectItem for HistoryLocaleOption {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        match self {
            Self::All => SharedString::from(t(keys::HISTORY_LOCALE_ALL)),
            Self::Locale(opt) => opt.title(),
        }
    }

    fn value(&self) -> &Self::Value {
        static ALL_VAL: SharedString = SharedString::new_static(ALL_LOCALES_SENTINEL);
        match self {
            Self::All => &ALL_VAL,
            Self::Locale(opt) => opt.value(),
        }
    }

    fn render(&self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        match self {
            Self::All => div()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(t(keys::HISTORY_LOCALE_ALL))
                .into_any_element(),
            Self::Locale(opt) => opt.render(window, cx).into_any_element(),
        }
    }

    fn matches(&self, query: &str) -> bool {
        match self {
            Self::All => t(keys::HISTORY_LOCALE_ALL)
                .to_lowercase()
                .contains(&query.to_lowercase()),
            Self::Locale(opt) => opt.matches(query),
        }
    }
}

/// Active context displayed by [`HistoryPanelView`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HistoryScope {
    /// No open project or glossary.
    #[default]
    None,
    /// Per-locale (or all-languages when `locale` is `None`) edit history for an open project.
    Locale {
        /// Canonical project root directory.
        project_root: PathBuf,
        /// Human-readable project name.
        project_name: String,
        /// Currently displayed locale tag (`None` = all languages).
        locale: Option<String>,
        /// All configured locales in the project for quick switching.
        available_locales: Vec<String>,
        /// Whether `locale` is the project's source locale.
        is_source: bool,
    },
    /// Aggregated per-locale (or all-languages) edit history across all member projects in an open workspace.
    Workspace {
        /// Canonical workspace root directory.
        workspace_root: PathBuf,
        /// Human-readable workspace name.
        workspace_name: String,
        /// Currently displayed locale tag across workspace members (`None` = all languages).
        locale: Option<String>,
        /// Deduplicated union of configured locales across workspace members.
        available_locales: Vec<String>,
    },
    /// Per-glossary edit history when a glossary tab is focused.
    Glossary {
        /// Glossary UUID.
        glossary_id: String,
        /// Human-readable glossary name.
        glossary_name: String,
    },
}

/// Locale history item tagged with its owning member project for workspace-wide history views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceHistoryItem {
    /// Canonical root directory of the owning member project.
    pub project_root: PathBuf,
    /// Human-readable name of the owning member project.
    pub project_name: String,
    /// Underlying locale history item.
    pub item: LocaleHistoryItem,
}

/// Filter tab selection for locale history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryFilter {
    /// Show all messages, comments, documents and notes (default).
    #[default]
    All,
    /// Show messages, Fluent attributes and Fluent terms.
    Messages,
    /// Show entry-level translator comments and file-level resource comments.
    Comments,
    /// Show plain-text document edits (`.md`, `.txt`).
    Documents,
    /// Show locale-specific message and document note edits.
    Notes,
    /// Show glossary term and translation edits.
    Terms,
}

impl HistoryFilter {
    /// Returns the matching [`HistoryItemKind`] values for SQL-side locale filtering.
    pub fn to_locale_kinds(self) -> Option<Vec<HistoryItemKind>> {
        match self {
            Self::Messages => Some(vec![
                HistoryItemKind::Message,
                HistoryItemKind::Attribute,
                HistoryItemKind::Term,
            ]),
            Self::Comments => Some(vec![
                HistoryItemKind::Comment,
                HistoryItemKind::ResourceComment,
            ]),
            Self::Documents => Some(vec![HistoryItemKind::Document]),
            Self::Notes => Some(vec![HistoryItemKind::Note]),
            Self::Terms => Some(Vec::new()),
            Self::All => Some(vec![
                HistoryItemKind::Message,
                HistoryItemKind::Attribute,
                HistoryItemKind::Term,
                HistoryItemKind::Document,
                HistoryItemKind::Note,
            ]),
        }
    }

    /// Returns `true` when glossary term/translation history should be included.
    pub fn includes_glossary_terms(self) -> bool {
        matches!(self, Self::All | Self::Terms)
    }

    /// Returns `true` if `kind` matches this filter.
    pub fn matches_locale_kind(self, kind: HistoryItemKind) -> bool {
        match self {
            Self::Messages => matches!(
                kind,
                HistoryItemKind::Message | HistoryItemKind::Attribute | HistoryItemKind::Term
            ),
            Self::Comments => matches!(
                kind,
                HistoryItemKind::Comment | HistoryItemKind::ResourceComment
            ),
            Self::Documents => matches!(kind, HistoryItemKind::Document),
            Self::Notes => matches!(kind, HistoryItemKind::Note),
            Self::Terms => false,
            Self::All => !matches!(
                kind,
                HistoryItemKind::Comment | HistoryItemKind::ResourceComment
            ),
        }
    }
}

/// Events emitted by [`HistoryPanelView`] to its host [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryPanelEvent {
    /// User clicked the panel close button.
    Close,
    /// User switched the active locale inside the History sidebar (`None` = all languages).
    SelectLocale(Option<String>),
    /// User chose to revert a locale message/attribute/term/comment to a historical commit.
    RevertLocaleItem {
        /// Owning project root when reverting from a workspace-wide history view.
        project_root: Option<PathBuf>,
        /// Locale tag.
        locale: String,
        /// Entry key (or relative file path for resource comments).
        entry_key: String,
        /// Attribute name when reverting a Fluent attribute.
        attribute_name: Option<String>,
        /// Item kind.
        kind: HistoryItemKind,
        /// Hex-encoded Automerge `ChangeHash`.
        change_hash_hex: String,
        /// When `true` (deleted rows), restore from the commit immediately prior to deletion.
        restore_deleted_previous: bool,
    },
    /// User chose to revert a glossary term/translation to a historical commit.
    RevertGlossaryItem {
        /// Glossary UUID.
        glossary_id: String,
        /// Term UUID.
        term_id: String,
        /// Human-readable term label for status notifications.
        term_label: String,
        /// Hex-encoded Automerge `ChangeHash`.
        change_hash_hex: String,
        /// When `true` (deleted rows), restore from the commit immediately prior to deletion.
        restore_deleted_previous: bool,
    },
    /// User chose to compare a historical locale item against the current version in a diff modal.
    CompareWithCurrent {
        /// Owning project root when opened from a workspace-wide history view.
        project_root: Option<PathBuf>,
        /// Locale tag.
        locale: String,
        /// Entry key or relative document path.
        entry_key: String,
        /// Optional Fluent attribute name.
        attribute_name: Option<String>,
        /// Item kind.
        kind: HistoryItemKind,
        /// Hex-encoded Automerge `ChangeHash`.
        change_hash_hex: String,
        /// Commit timestamp in Unix epoch milliseconds.
        created_at: i64,
        /// Author label of the historical commit.
        author_label: String,
        /// Historical value (or previous value when deleted).
        historical_value: String,
        /// `true` when `historical_value` is a truncated preview that must be fetched in full.
        is_truncated: bool,
        /// When `true` (deleted rows), reverting restores the commit immediately prior to deletion.
        restore_deleted_previous: bool,
    },
    /// User chose to copy the full historical value of a truncated row.
    CopyRowValue {
        /// Owning project root when copied from a workspace-wide history view.
        project_root: Option<PathBuf>,
        /// Locale tag.
        locale: String,
        /// Entry key or relative document path.
        entry_key: String,
        /// Optional Fluent attribute name or document note ID.
        attribute_name: Option<String>,
        /// Item kind.
        kind: HistoryItemKind,
        /// Hex-encoded Automerge `ChangeHash`.
        change_hash_hex: String,
        /// When `true` (deleted rows), copy from the commit immediately prior to deletion.
        restore_deleted_previous: bool,
    },
    /// User chose to open the source file containing this history item.
    OpenFile {
        /// Owning project root when opening from a workspace-wide history view.
        project_root: Option<PathBuf>,
        /// Locale tag of the clicked history row.
        locale: String,
        /// Relative source file path (e.g. `"ui.mf2"`).
        rel_path: String,
        /// Entry key.
        entry_key: String,
    },
    /// Virtualized list scrolled near the bottom while older history pages remain available.
    LoadMore,
    /// User switched the active category tab (`Messages`, `Comments`, `Documents`, `Notes`, `All`).
    SetFilter(HistoryFilter),
    /// User edited the search input query (host debounces and re-queries SQLite).
    SetSearchQuery(String),
    /// User toggled the "Edited" filter (omit items with no subsequent edits).
    SetEditedOnly(bool),
    /// User edited or cleared the search input away from a pinned message key filter.
    ClearEntryKeyFilter,
}

/// Unified row entry rendered inside the virtualized history list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HistoryRowItem {
    Locale(LocaleHistoryItem),
    WorkspaceLocale(WorkspaceHistoryItem),
    Glossary(GlossaryHistoryItem),
}

impl HistoryRowItem {
    fn display_key(&self) -> String {
        match self {
            Self::Locale(item) => format_locale_entry_key(item),
            Self::WorkspaceLocale(ws) => format_locale_entry_key(&ws.item),
            Self::Glossary(item) => match item.locale.as_deref() {
                Some(loc) => format!("{} ({loc})", item.term_label),
                None => item.term_label.clone(),
            },
        }
    }

    fn file_label(&self) -> String {
        match self {
            Self::Locale(item) => item.file_path.clone(),
            Self::WorkspaceLocale(ws) => format!("{} / {}", ws.project_name, ws.item.file_path),
            Self::Glossary(item) => item.file_label.clone(),
        }
    }

    fn author_label(&self) -> &str {
        match self {
            Self::Locale(item) => &item.author_label,
            Self::WorkspaceLocale(ws) => &ws.item.author_label,
            Self::Glossary(item) => &item.author_label,
        }
    }

    fn created_at(&self) -> i64 {
        match self {
            Self::Locale(item) => item.created_at,
            Self::WorkspaceLocale(ws) => ws.item.created_at,
            Self::Glossary(item) => item.created_at,
        }
    }

    fn kind(&self) -> HistoryItemKind {
        match self {
            Self::Locale(item) => item.kind,
            Self::WorkspaceLocale(ws) => ws.item.kind,
            Self::Glossary(item) => item.kind,
        }
    }

    fn action(&self) -> HistoryChangeAction {
        match self {
            Self::Locale(item) => item.action,
            Self::WorkspaceLocale(ws) => ws.item.action,
            Self::Glossary(item) => item.action,
        }
    }

    fn value(&self) -> Option<&str> {
        match self {
            Self::Locale(item) => item.value.as_deref(),
            Self::WorkspaceLocale(ws) => ws.item.value.as_deref(),
            Self::Glossary(item) => item.value.as_deref(),
        }
    }

    fn previous_value(&self) -> Option<&str> {
        match self {
            Self::Locale(item) => item.previous_value.as_deref(),
            Self::WorkspaceLocale(ws) => ws.item.previous_value.as_deref(),
            Self::Glossary(item) => item.previous_value.as_deref(),
        }
    }

    fn is_truncated(&self) -> bool {
        match self {
            Self::Locale(item) => item.is_truncated,
            Self::WorkspaceLocale(ws) => ws.item.is_truncated,
            Self::Glossary(item) => item.is_truncated,
        }
    }

    fn locale_tag(&self) -> Option<&str> {
        match self {
            Self::Locale(item) => Some(item.locale.as_str()),
            Self::WorkspaceLocale(ws) => Some(ws.item.locale.as_str()),
            Self::Glossary(item) => item.locale.as_deref(),
        }
    }

    fn group_key(&self) -> String {
        match self {
            Self::Locale(item) => format!(
                "locale:{}:{}:{}:{}:{:?}",
                item.locale,
                item.file_path,
                item.entry_key,
                item.attribute_name.as_deref().unwrap_or(""),
                item.kind
            ),
            Self::WorkspaceLocale(ws) => format!(
                "ws:{}:{}:{}:{}:{}:{:?}",
                ws.project_root.display(),
                ws.item.locale,
                ws.item.file_path,
                ws.item.entry_key,
                ws.item.attribute_name.as_deref().unwrap_or(""),
                ws.item.kind
            ),
            Self::Glossary(item) => format!(
                "glossary:{}:{}:{}:{:?}",
                item.glossary_id,
                item.term_id,
                item.locale.as_deref().unwrap_or(""),
                item.kind
            ),
        }
    }

    fn matches_query(&self, query_lower: &str) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        self.display_key().to_lowercase().contains(query_lower)
            || self.file_label().to_lowercase().contains(query_lower)
            || self.author_label().to_lowercase().contains(query_lower)
            || self
                .value()
                .is_some_and(|v| v.to_lowercase().contains(query_lower))
            || self
                .previous_value()
                .is_some_and(|v| v.to_lowercase().contains(query_lower))
    }
}

/// Flattened virtualized row representing a primary row, indented older version or pagination footer.
#[derive(Debug, Clone)]
enum VisibleHistoryRow {
    Primary {
        group_key: String,
        item: HistoryRowItem,
        older_count: usize,
        is_expanded: bool,
    },
    Child {
        item: HistoryRowItem,
    },
    LoadingMore,
}

impl VisibleHistoryRow {
    fn item(&self) -> Option<&HistoryRowItem> {
        match self {
            Self::Primary { item, .. } | Self::Child { item } => Some(item),
            Self::LoadingMore => None,
        }
    }
}

/// Right-hand History & Time Travel sidebar view.
pub struct HistoryPanelView {
    scope: HistoryScope,
    filter: HistoryFilter,
    edited_only: bool,
    locale_select: Entity<SelectState<SearchableVec<HistoryLocaleOption>>>,
    synced_locale_select: Option<(Option<String>, Vec<String>)>,
    search_input: Entity<InputState>,
    search_query: String,
    pinned_entry_key: Option<String>,
    auto_expand_pinned: bool,
    pending_sync_search_input: bool,
    locale_items: Vec<LocaleHistoryItem>,
    workspace_items: Vec<WorkspaceHistoryItem>,
    glossary_items: Vec<GlossaryHistoryItem>,
    expanded_groups: HashSet<String>,
    visible_rows: Vec<VisibleHistoryRow>,
    is_busy: bool,
    is_loading_initial: bool,
    is_loading_more: bool,
    has_more: bool,
    readonly: bool,
    list_state: ListState,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HistoryPanelEvent> for HistoryPanelView {}

impl HistoryPanelView {
    /// Creates an empty [`HistoryPanelView`] ready to be mounted in the right-hand split.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let locale_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Vec::<HistoryLocaleOption>::new()),
                None,
                window,
                cx,
            )
            .searchable(true)
        });
        let locale_sub = cx.subscribe(
            &locale_select,
            |this, _select, event: &SelectEvent<SearchableVec<HistoryLocaleOption>>, cx| {
                if let SelectEvent::Confirm(Some(tag)) = event {
                    let next_loc = (!tag.is_empty()).then(|| tag.to_string());
                    let current = match &this.scope {
                        HistoryScope::Locale { locale, .. }
                        | HistoryScope::Workspace { locale, .. } => locale.as_deref(),
                        _ => None,
                    };
                    if current != next_loc.as_deref() {
                        cx.emit(HistoryPanelEvent::SelectLocale(next_loc));
                    }
                }
            },
        );
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t(keys::HISTORY_SEARCH_PLACEHOLDER))
                .clean_on_escape()
        });
        let sub = cx.subscribe(&search_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_query = input.read(cx).value().to_string();
                if let Some(pinned) = this.pinned_entry_key.as_deref()
                    && this.search_query.trim() != pinned
                {
                    this.pinned_entry_key = None;
                    this.auto_expand_pinned = false;
                    cx.emit(HistoryPanelEvent::ClearEntryKeyFilter);
                }
                cx.emit(HistoryPanelEvent::SetSearchQuery(this.search_query.clone()));
                this.rebuild_filtered_rows();
                cx.notify();
            }
        });
        Self {
            scope: HistoryScope::None,
            filter: HistoryFilter::All,
            edited_only: true,
            locale_select,
            synced_locale_select: None,
            search_input,
            search_query: String::new(),
            pinned_entry_key: None,
            auto_expand_pinned: false,
            pending_sync_search_input: false,
            locale_items: Vec::new(),
            workspace_items: Vec::new(),
            glossary_items: Vec::new(),
            expanded_groups: HashSet::new(),
            visible_rows: Vec::new(),
            is_busy: false,
            is_loading_initial: false,
            is_loading_more: false,
            has_more: false,
            readonly: false,
            list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            _subscriptions: vec![locale_sub, sub],
        }
    }

    /// Returns the currently displayed [`HistoryScope`].
    pub fn scope(&self) -> &HistoryScope {
        &self.scope
    }

    /// Returns the active [`HistoryFilter`].
    pub fn filter(&self) -> HistoryFilter {
        self.filter
    }

    /// Returns `true` when items with no subsequent edits (only an initial `Added` commit) are hidden.
    pub fn edited_only(&self) -> bool {
        self.edited_only
    }

    /// Toggles whether items with no subsequent edits are omitted from the list.
    pub fn set_edited_only(&mut self, edited_only: bool, cx: &mut Context<Self>) {
        if self.edited_only != edited_only {
            self.edited_only = edited_only;
            self.rebuild_filtered_rows();
            cx.notify();
        }
    }

    /// Returns `true` while a background history load or revert operation is in flight.
    pub fn is_busy(&self) -> bool {
        self.is_busy
    }

    /// Sets the lightweight in-panel busy indicator (prevents duplicate revert triggers while busy).
    pub fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.is_busy != busy {
            self.is_busy = busy;
            cx.notify();
        }
    }

    /// Returns `true` when the panel is locked into read-only mode (e.g., while AI is streaming).
    pub fn is_readonly(&self) -> bool {
        self.readonly
    }

    /// Locks or unlocks mutating actions (such as revert) while browsing remains available.
    pub fn set_readonly(&mut self, readonly: bool, cx: &mut Context<Self>) {
        if self.readonly != readonly {
            self.readonly = readonly;
            cx.notify();
        }
    }

    /// Returns `true` while the initial page for the active scope is loading.
    pub fn is_loading_initial(&self) -> bool {
        self.is_loading_initial
    }

    /// Returns `true` while an additional older history page is loading on scroll.
    pub fn is_loading_more(&self) -> bool {
        self.is_loading_more
    }

    /// Returns `true` when additional older history pages remain available to lazy-load.
    pub fn has_more(&self) -> bool {
        self.has_more
    }

    /// Sets the bottom pagination loading flag (also guards against duplicate `LoadMore` emissions).
    pub fn set_loading_more(&mut self, loading: bool, cx: &mut Context<Self>) {
        if self.is_loading_more != loading {
            self.is_loading_more = loading;
            self.rebuild_filtered_rows_preserving_scroll(true);
            cx.notify();
        }
    }

    /// Immediately transitions the panel header/scope and shows the centered spinning preloader
    /// while page 1 loads asynchronously off the UI thread.
    pub fn begin_loading_scope(&mut self, scope: HistoryScope, cx: &mut Context<Self>) {
        self.scope = scope;
        self.locale_items.clear();
        self.workspace_items.clear();
        self.glossary_items.clear();
        self.expanded_groups.clear();
        self.visible_rows.clear();
        self.has_more = false;
        self.is_loading_more = false;
        self.is_loading_initial = true;
        self.list_state.reset(0);
        cx.notify();
    }

    /// Returns the number of visible filtered history rows (primary rows plus any expanded older versions).
    pub fn visible_row_count(&self) -> usize {
        self.visible_rows
            .iter()
            .filter(|r| !matches!(r, VisibleHistoryRow::LoadingMore))
            .count()
    }

    /// Returns `true` if row `ix` is an expanded primary group row.
    pub fn is_row_expanded(&self, ix: usize) -> bool {
        matches!(
            self.visible_rows.get(ix),
            Some(VisibleHistoryRow::Primary {
                is_expanded: true,
                ..
            })
        )
    }

    /// Returns `true` if row `ix` is an indented older-version child row.
    pub fn is_row_child(&self, ix: usize) -> bool {
        matches!(
            self.visible_rows.get(ix),
            Some(VisibleHistoryRow::Child { .. })
        )
    }

    /// Toggles expansion for a primary group row at `ix` when it has older versions.
    pub fn toggle_group_at_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(VisibleHistoryRow::Primary {
            group_key,
            older_count,
            ..
        }) = self.visible_rows.get(ix)
        else {
            return;
        };
        if *older_count == 0 {
            return;
        }
        let key = group_key.clone();
        if !self.expanded_groups.remove(&key) {
            self.expanded_groups.insert(key);
        }
        self.rebuild_filtered_rows_preserving_scroll(true);
        cx.notify();
    }

    /// Clears the view when no project or glossary is open.
    pub fn set_empty(&mut self, cx: &mut Context<Self>) {
        if self.scope == HistoryScope::None
            && self.locale_items.is_empty()
            && self.workspace_items.is_empty()
            && self.glossary_items.is_empty()
            && !self.is_loading_initial
        {
            return;
        }
        self.scope = HistoryScope::None;
        self.locale_items.clear();
        self.workspace_items.clear();
        self.glossary_items.clear();
        self.expanded_groups.clear();
        self.has_more = false;
        self.is_loading_initial = false;
        self.is_loading_more = false;
        self.rebuild_filtered_rows();
        cx.notify();
    }

    /// Updates the panel to display per-locale (or all-languages) history items for a single project.
    #[allow(clippy::too_many_arguments)]
    pub fn set_locale_history(
        &mut self,
        project_root: PathBuf,
        project_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        is_source: bool,
        items: Vec<LocaleHistoryItem>,
        cx: &mut Context<Self>,
    ) {
        self.set_locale_history_page(
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
            items,
            false,
            cx,
        );
    }

    /// Updates the panel with page 1 of per-locale (or all-languages) history items, optional
    /// associated glossary term history items (for `All` and `Terms` tabs) and pagination metadata.
    #[allow(clippy::too_many_arguments)]
    pub fn set_locale_history_with_terms_page(
        &mut self,
        project_root: PathBuf,
        project_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        is_source: bool,
        items: Vec<LocaleHistoryItem>,
        glossary_items: Vec<GlossaryHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        let new_scope = HistoryScope::Locale {
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
        };
        if self.scope == new_scope
            && self.locale_items == items
            && self.glossary_items == glossary_items
            && self.has_more == has_more
            && !self.is_loading_initial
            && !self.is_loading_more
        {
            return;
        }
        let same_scope = self.scope == new_scope;
        if !same_scope {
            self.expanded_groups.clear();
            if self.pinned_entry_key.is_some() {
                self.auto_expand_pinned = true;
            }
        }
        self.scope = new_scope;
        self.locale_items = items;
        self.workspace_items.clear();
        self.glossary_items = glossary_items;
        self.has_more = has_more;
        self.is_loading_initial = false;
        self.is_loading_more = false;
        self.rebuild_filtered_rows_preserving_scroll(same_scope);
        cx.notify();
    }

    /// Updates the panel with page 1 of per-locale (or all-languages) history items and pagination metadata.
    #[allow(clippy::too_many_arguments)]
    pub fn set_locale_history_page(
        &mut self,
        project_root: PathBuf,
        project_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        is_source: bool,
        items: Vec<LocaleHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        self.set_locale_history_with_terms_page(
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
            items,
            Vec::new(),
            has_more,
            cx,
        );
    }

    /// Appends a subsequent page of older locale history items (and optional glossary term items)
    /// while preserving scroll position.
    pub fn append_locale_history_with_terms_page(
        &mut self,
        items: Vec<LocaleHistoryItem>,
        glossary_items: Vec<GlossaryHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        self.locale_items.extend(items);
        self.glossary_items.extend(glossary_items);
        self.has_more = has_more;
        self.is_loading_more = false;
        self.rebuild_filtered_rows_preserving_scroll(true);
        cx.notify();
    }

    /// Appends a subsequent page of older locale history items while preserving scroll position.
    pub fn append_locale_history_page(
        &mut self,
        items: Vec<LocaleHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        self.append_locale_history_with_terms_page(items, Vec::new(), has_more, cx);
    }

    /// Updates the panel to display aggregated per-locale (or all-languages) history items across a workspace.
    pub fn set_workspace_history(
        &mut self,
        workspace_root: PathBuf,
        workspace_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        items: Vec<WorkspaceHistoryItem>,
        cx: &mut Context<Self>,
    ) {
        self.set_workspace_history_page(
            workspace_root,
            workspace_name,
            locale,
            available_locales,
            items,
            false,
            cx,
        );
    }

    /// Updates the panel with page 1 of workspace-wide history items, optional associated glossary
    /// term history items and pagination metadata.
    #[allow(clippy::too_many_arguments)]
    pub fn set_workspace_history_with_terms_page(
        &mut self,
        workspace_root: PathBuf,
        workspace_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        items: Vec<WorkspaceHistoryItem>,
        glossary_items: Vec<GlossaryHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        let new_scope = HistoryScope::Workspace {
            workspace_root,
            workspace_name,
            locale,
            available_locales,
        };
        if self.scope == new_scope
            && self.workspace_items == items
            && self.glossary_items == glossary_items
            && self.has_more == has_more
            && !self.is_loading_initial
            && !self.is_loading_more
        {
            return;
        }
        let same_scope = self.scope == new_scope;
        if !same_scope {
            self.expanded_groups.clear();
            if self.pinned_entry_key.is_some() {
                self.auto_expand_pinned = true;
            }
        }
        self.scope = new_scope;
        self.workspace_items = items;
        self.locale_items.clear();
        self.glossary_items = glossary_items;
        self.has_more = has_more;
        self.is_loading_initial = false;
        self.is_loading_more = false;
        self.rebuild_filtered_rows_preserving_scroll(same_scope);
        cx.notify();
    }

    /// Updates the panel with page 1 of workspace-wide history items and pagination metadata.
    #[allow(clippy::too_many_arguments)]
    pub fn set_workspace_history_page(
        &mut self,
        workspace_root: PathBuf,
        workspace_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        items: Vec<WorkspaceHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        self.set_workspace_history_with_terms_page(
            workspace_root,
            workspace_name,
            locale,
            available_locales,
            items,
            Vec::new(),
            has_more,
            cx,
        );
    }

    /// Appends a subsequent page of older workspace history items (and optional glossary term items)
    /// while preserving scroll position.
    pub fn append_workspace_history_with_terms_page(
        &mut self,
        items: Vec<WorkspaceHistoryItem>,
        glossary_items: Vec<GlossaryHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        self.workspace_items.extend(items);
        self.glossary_items.extend(glossary_items);
        self.has_more = has_more;
        self.is_loading_more = false;
        self.rebuild_filtered_rows_preserving_scroll(true);
        cx.notify();
    }

    /// Appends a subsequent page of older workspace history items while preserving scroll position.
    pub fn append_workspace_history_page(
        &mut self,
        items: Vec<WorkspaceHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        self.append_workspace_history_with_terms_page(items, Vec::new(), has_more, cx);
    }

    /// Updates the panel to display per-glossary history items.
    pub fn set_glossary_history(
        &mut self,
        glossary_id: String,
        glossary_name: String,
        items: Vec<GlossaryHistoryItem>,
        cx: &mut Context<Self>,
    ) {
        self.set_glossary_history_page(glossary_id, glossary_name, items, false, cx);
    }

    /// Updates the panel with page 1 of glossary history items and pagination metadata.
    pub fn set_glossary_history_page(
        &mut self,
        glossary_id: String,
        glossary_name: String,
        items: Vec<GlossaryHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        let new_scope = HistoryScope::Glossary {
            glossary_id,
            glossary_name,
        };
        if self.scope == new_scope
            && self.glossary_items == items
            && self.has_more == has_more
            && !self.is_loading_initial
            && !self.is_loading_more
        {
            return;
        }
        let same_scope = self.scope == new_scope;
        if !same_scope {
            self.expanded_groups.clear();
            if self.pinned_entry_key.is_some() {
                self.auto_expand_pinned = true;
            }
        }
        self.scope = new_scope;
        self.glossary_items = items;
        self.locale_items.clear();
        self.workspace_items.clear();
        self.has_more = has_more;
        self.is_loading_initial = false;
        self.is_loading_more = false;
        self.rebuild_filtered_rows_preserving_scroll(same_scope);
        cx.notify();
    }

    /// Appends a subsequent page of older glossary history items while preserving scroll position.
    pub fn append_glossary_history_page(
        &mut self,
        items: Vec<GlossaryHistoryItem>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        self.glossary_items.extend(items);
        self.has_more = has_more;
        self.is_loading_more = false;
        self.rebuild_filtered_rows_preserving_scroll(true);
        cx.notify();
    }

    /// Switches the active locale filter pill (`Messages`, `Comments` or `All`).
    pub fn set_filter(&mut self, filter: HistoryFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.rebuild_filtered_rows();
            cx.notify();
        }
    }

    /// Returns the currently pinned message key filter, if any.
    pub fn pinned_entry_key(&self) -> Option<&str> {
        self.pinned_entry_key.as_deref()
    }

    /// Pins the History sidebar to a specific message key, prefilling the search input and
    /// scheduling auto-expansion of its version group once loaded.
    pub fn set_pinned_entry_key(
        &mut self,
        key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key {
            Some(k) => {
                self.pinned_entry_key = Some(k.clone());
                self.auto_expand_pinned = true;
                self.pending_sync_search_input = false;
                self.expanded_groups.clear();
                self.search_query = k.clone();
                self.search_input.update(cx, |state, cx| {
                    state.set_value(k, window, cx);
                });
                self.rebuild_filtered_rows();
                cx.notify();
            }
            None => {
                let old = self.pinned_entry_key.take();
                self.auto_expand_pinned = false;
                self.pending_sync_search_input = false;
                if old.as_deref() == Some(self.search_query.trim()) {
                    self.search_query.clear();
                    self.search_input.update(cx, |state, cx| {
                        state.set_value(String::new(), window, cx);
                    });
                    self.rebuild_filtered_rows();
                }
                cx.notify();
            }
        }
    }

    /// Clears any pinned message key filter without requiring a `Window` reference.
    /// If the search input still holds the pinned key, it is cleared on the next render.
    pub fn clear_pinned_entry_key(&mut self, cx: &mut Context<Self>) {
        let Some(old) = self.pinned_entry_key.take() else {
            return;
        };
        self.auto_expand_pinned = false;
        if self.search_query.trim() == old {
            self.search_query.clear();
            self.pending_sync_search_input = true;
            self.rebuild_filtered_rows();
        }
        cx.notify();
    }

    /// Selects a locale in the dropdown (`None` = all languages) and emits
    /// [`HistoryPanelEvent::SelectLocale`].
    pub fn select_locale(
        &mut self,
        locale: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let val = match locale {
            Some(loc) => SharedString::from(loc.to_string()),
            None => SharedString::new_static(ALL_LOCALES_SENTINEL),
        };
        self.locale_select.update(cx, |sel, cx| {
            sel.set_selected_value(&val, window, cx);
        });
        cx.emit(HistoryPanelEvent::SelectLocale(locale.map(str::to_string)));
    }

    /// Updates the search query programmatically (useful in tests and keyboard flows).
    pub fn set_search_query(
        &mut self,
        query: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let q = query.into();
        self.search_query = q.clone();
        if let Some(pinned) = self.pinned_entry_key.as_deref()
            && self.search_query.trim() != pinned
        {
            self.pinned_entry_key = None;
            self.auto_expand_pinned = false;
            cx.emit(HistoryPanelEvent::ClearEntryKeyFilter);
        }
        self.search_input.update(cx, |state, cx| {
            state.set_value(q, window, cx);
        });
        self.rebuild_filtered_rows();
        cx.notify();
    }

    /// Triggers a compare-with-current diff modal event for row `ix`.
    pub fn trigger_compare_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(visible) = self.visible_rows.get(ix) else {
            return;
        };
        let Some(item) = visible.item() else {
            return;
        };
        let is_current_live = matches!(visible, VisibleHistoryRow::Primary { .. })
            && item.action() != HistoryChangeAction::Deleted;
        if is_current_live {
            return;
        }
        let historical_value = item
            .value()
            .or_else(|| item.previous_value())
            .unwrap_or_default()
            .to_string();
        match item {
            HistoryRowItem::Locale(item) => {
                cx.emit(HistoryPanelEvent::CompareWithCurrent {
                    project_root: None,
                    locale: item.locale.clone(),
                    entry_key: item.entry_key.clone(),
                    attribute_name: item.attribute_name.clone(),
                    kind: item.kind,
                    change_hash_hex: item.change_hash_hex.clone(),
                    created_at: item.created_at,
                    author_label: item.author_label.clone(),
                    historical_value,
                    is_truncated: item.is_truncated,
                    restore_deleted_previous: item.action == HistoryChangeAction::Deleted,
                });
            }
            HistoryRowItem::WorkspaceLocale(ws) => {
                cx.emit(HistoryPanelEvent::CompareWithCurrent {
                    project_root: Some(ws.project_root.clone()),
                    locale: ws.item.locale.clone(),
                    entry_key: ws.item.entry_key.clone(),
                    attribute_name: ws.item.attribute_name.clone(),
                    kind: ws.item.kind,
                    change_hash_hex: ws.item.change_hash_hex.clone(),
                    created_at: ws.item.created_at,
                    author_label: ws.item.author_label.clone(),
                    historical_value,
                    is_truncated: ws.item.is_truncated,
                    restore_deleted_previous: ws.item.action == HistoryChangeAction::Deleted,
                });
            }
            HistoryRowItem::Glossary(_) => {}
        }
    }

    /// Triggers copying a row's full historical value (synchronously if untruncated, or via
    /// [`HistoryPanelEvent::CopyRowValue`] when lazy full-text loading is required).
    pub fn trigger_copy_row(&mut self, ix: usize, fallback_text: String, cx: &mut Context<Self>) {
        let Some(visible) = self.visible_rows.get(ix) else {
            return;
        };
        let Some(item) = visible.item() else {
            return;
        };
        if !item.is_truncated() {
            cx.write_to_clipboard(ClipboardItem::new_string(fallback_text));
            return;
        }
        match item {
            HistoryRowItem::Locale(item) => {
                cx.emit(HistoryPanelEvent::CopyRowValue {
                    project_root: None,
                    locale: item.locale.clone(),
                    entry_key: item.entry_key.clone(),
                    attribute_name: item.attribute_name.clone(),
                    kind: item.kind,
                    change_hash_hex: item.change_hash_hex.clone(),
                    restore_deleted_previous: item.action == HistoryChangeAction::Deleted,
                });
            }
            HistoryRowItem::WorkspaceLocale(ws) => {
                cx.emit(HistoryPanelEvent::CopyRowValue {
                    project_root: Some(ws.project_root.clone()),
                    locale: ws.item.locale.clone(),
                    entry_key: ws.item.entry_key.clone(),
                    attribute_name: ws.item.attribute_name.clone(),
                    kind: ws.item.kind,
                    change_hash_hex: ws.item.change_hash_hex.clone(),
                    restore_deleted_previous: ws.item.action == HistoryChangeAction::Deleted,
                });
            }
            HistoryRowItem::Glossary(_) => {
                cx.write_to_clipboard(ClipboardItem::new_string(fallback_text));
            }
        }
    }

    /// Triggers a revert event for row `ix` (primary or expanded child; also invoked from context menu).
    pub fn trigger_revert_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.is_busy || self.readonly {
            return;
        }
        let Some(visible) = self.visible_rows.get(ix) else {
            return;
        };
        let Some(item) = visible.item() else {
            return;
        };
        let is_current_live = matches!(visible, VisibleHistoryRow::Primary { .. })
            && item.action() != HistoryChangeAction::Deleted;
        if is_current_live {
            return;
        }
        match item {
            HistoryRowItem::Locale(item) => {
                cx.emit(HistoryPanelEvent::RevertLocaleItem {
                    project_root: None,
                    locale: item.locale.clone(),
                    entry_key: item.entry_key.clone(),
                    attribute_name: item.attribute_name.clone(),
                    kind: item.kind,
                    change_hash_hex: item.change_hash_hex.clone(),
                    restore_deleted_previous: item.action == HistoryChangeAction::Deleted,
                });
            }
            HistoryRowItem::WorkspaceLocale(ws) => {
                cx.emit(HistoryPanelEvent::RevertLocaleItem {
                    project_root: Some(ws.project_root.clone()),
                    locale: ws.item.locale.clone(),
                    entry_key: ws.item.entry_key.clone(),
                    attribute_name: ws.item.attribute_name.clone(),
                    kind: ws.item.kind,
                    change_hash_hex: ws.item.change_hash_hex.clone(),
                    restore_deleted_previous: ws.item.action == HistoryChangeAction::Deleted,
                });
            }
            HistoryRowItem::Glossary(item) => {
                cx.emit(HistoryPanelEvent::RevertGlossaryItem {
                    glossary_id: item.glossary_id.clone(),
                    term_id: item.term_id.clone(),
                    term_label: item.term_label.clone(),
                    change_hash_hex: item.change_hash_hex.clone(),
                    restore_deleted_previous: item.action == HistoryChangeAction::Deleted,
                });
            }
        }
    }

    fn rebuild_filtered_rows(&mut self) {
        self.rebuild_filtered_rows_preserving_scroll(false);
    }

    fn rebuild_filtered_rows_preserving_scroll(&mut self, preserve_scroll: bool) {
        let query_lower = self.search_query.trim().to_lowercase();
        let matching_rows: Vec<HistoryRowItem> = match &self.scope {
            HistoryScope::None => Vec::new(),
            HistoryScope::Locale { .. } => {
                let mut rows: Vec<HistoryRowItem> = self
                    .locale_items
                    .iter()
                    .filter(|item| self.filter.matches_locale_kind(item.kind))
                    .cloned()
                    .map(HistoryRowItem::Locale)
                    .filter(|row| row.matches_query(&query_lower))
                    .collect();
                if self.filter.includes_glossary_terms() {
                    rows.extend(
                        self.glossary_items
                            .iter()
                            .cloned()
                            .map(HistoryRowItem::Glossary)
                            .filter(|row| row.matches_query(&query_lower)),
                    );
                    rows.sort_by_key(|r| std::cmp::Reverse(r.created_at()));
                }
                rows
            }
            HistoryScope::Workspace { .. } => {
                let mut rows: Vec<HistoryRowItem> = self
                    .workspace_items
                    .iter()
                    .filter(|ws| self.filter.matches_locale_kind(ws.item.kind))
                    .cloned()
                    .map(HistoryRowItem::WorkspaceLocale)
                    .filter(|row| row.matches_query(&query_lower))
                    .collect();
                if self.filter.includes_glossary_terms() {
                    rows.extend(
                        self.glossary_items
                            .iter()
                            .cloned()
                            .map(HistoryRowItem::Glossary)
                            .filter(|row| row.matches_query(&query_lower)),
                    );
                    rows.sort_by_key(|r| std::cmp::Reverse(r.created_at()));
                }
                rows
            }
            HistoryScope::Glossary { .. } => self
                .glossary_items
                .iter()
                .cloned()
                .map(HistoryRowItem::Glossary)
                .filter(|row| row.matches_query(&query_lower))
                .collect(),
        };

        // Group matching items by logical key while preserving newest-first order.
        let mut group_indices: HashMap<String, usize> = HashMap::new();
        let mut groups: Vec<(String, Vec<HistoryRowItem>)> = Vec::new();
        for row in matching_rows {
            let gkey = row.group_key();
            if let Some(&idx) = group_indices.get(&gkey) {
                groups[idx].1.push(row);
            } else {
                let idx = groups.len();
                group_indices.insert(gkey.clone(), idx);
                groups.push((gkey, vec![row]));
            }
        }

        let is_pinned = self.pinned_entry_key.is_some();
        if is_pinned && self.auto_expand_pinned && !groups.is_empty() {
            for (group_key, items) in &groups {
                if items.len() > 1 {
                    self.expanded_groups.insert(group_key.clone());
                }
            }
            self.auto_expand_pinned = false;
        }

        let mut visible = Vec::with_capacity(groups.len());
        for (group_key, mut items) in groups {
            if items.is_empty() {
                continue;
            }
            if !is_pinned
                && self.edited_only
                && items.len() == 1
                && items[0].action() == HistoryChangeAction::Added
            {
                continue;
            }
            let latest = items.remove(0);
            let older_count = items.len();
            let is_expanded = older_count > 0 && self.expanded_groups.contains(&group_key);
            visible.push(VisibleHistoryRow::Primary {
                group_key,
                item: latest,
                older_count,
                is_expanded,
            });
            if is_expanded {
                for older in items {
                    visible.push(VisibleHistoryRow::Child { item: older });
                }
            }
        }

        if self.has_more || self.is_loading_more {
            visible.push(VisibleHistoryRow::LoadingMore);
        }

        let prev_scroll = preserve_scroll.then(|| self.list_state.logical_scroll_top());
        let prev_len = self.list_state.item_count();
        self.visible_rows = visible;
        if let Some(scroll) = prev_scroll {
            self.list_state.splice(0..prev_len, self.visible_rows.len());
            self.list_state.scroll_to(scroll);
        } else {
            self.list_state.reset(self.visible_rows.len());
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let subtitle: SharedString = match &self.scope {
            HistoryScope::None => SharedString::default(),
            HistoryScope::Locale { project_name, .. } => project_name.clone().into(),
            HistoryScope::Workspace { workspace_name, .. } => workspace_name.clone().into(),
            HistoryScope::Glossary { glossary_name, .. } => glossary_name.clone().into(),
        };

        let close_btn = with_tooltip(
            "history-close-tip",
            t(keys::TOOLTIP_HISTORY_CLOSE),
            Button::new("history-close-btn")
                .accessibility_id("history.close-btn")
                .accessibility_label(t(keys::TOOLTIP_HISTORY_CLOSE))
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .on_click(cx.listener(|_this, _ev, _window, cx| {
                    cx.emit(HistoryPanelEvent::Close);
                })),
        );

        PanelTitleBar::new("history-title-bar")
            .test_support()
            .right_gap(px(4.0))
            .left(
                Icon::new(IconName::Undo2)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground),
            )
            .left(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::HISTORY_PANEL_TITLE)),
            )
            .left_when(!subtitle.is_empty(), || {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(subtitle)
                    .into_any_element()
            })
            .right_when(self.is_busy, || {
                Spinner::new()
                    .xsmall()
                    .color(cx.theme().primary)
                    .into_any_element()
            })
            .right(close_btn)
            .build(cx)
    }

    fn sync_locale_select_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desired = match &self.scope {
            HistoryScope::Locale {
                locale,
                available_locales,
                ..
            }
            | HistoryScope::Workspace {
                locale,
                available_locales,
                ..
            } => Some((locale.clone(), available_locales.clone())),
            _ => None,
        };
        if self.synced_locale_select == desired {
            return;
        }
        self.synced_locale_select = desired.clone();
        match desired {
            Some((locale, available_locales)) => {
                let mut options: Vec<HistoryLocaleOption> =
                    Vec::with_capacity(available_locales.len() + 1);
                options.push(HistoryLocaleOption::All);
                options.extend(
                    available_locales
                        .iter()
                        .map(|tag| HistoryLocaleOption::Locale(LocaleOption::from_tag(tag))),
                );
                let selected = match locale {
                    Some(loc) => SharedString::from(loc),
                    None => SharedString::new_static(ALL_LOCALES_SENTINEL),
                };
                self.locale_select.update(cx, |sel, cx| {
                    sel.set_items(SearchableVec::new(options), window, cx);
                    sel.set_selected_value(&selected, window, cx);
                });
            }
            None => {
                self.locale_select.update(cx, |sel, cx| {
                    sel.set_items(SearchableVec::new(Vec::new()), window, cx);
                    sel.set_selected_index(None, window, cx);
                });
            }
        }
    }

    fn render_locale_select(&self) -> Option<AnyElement> {
        let available_locales = match &self.scope {
            HistoryScope::Locale {
                available_locales, ..
            }
            | HistoryScope::Workspace {
                available_locales, ..
            } => available_locales,
            _ => return None,
        };
        if available_locales.len() <= 1 {
            return None;
        }
        Some(
            div()
                .id("history-locale-select")
                .test_support()
                .accessibility_id("history.locale-select")
                .w(px(122.))
                .flex_shrink_0()
                .child(with_tooltip(
                    "history-locale-select-tip",
                    t(keys::TOOLTIP_HISTORY_LOCALE_SELECT),
                    Select::new(&self.locale_select)
                        .accessibility_label(t(keys::TOOLTIP_HISTORY_LOCALE_SELECT))
                        .appearance(false)
                        .xsmall()
                        .search_placeholder(t(keys::CONFIG_EDITOR_FIELD_SOURCE_LOCALE_SEARCH))
                        .menu_width(px(236.))
                        .menu_max_h(px(260.))
                        .w_full(),
                ))
                .into_any_element(),
        )
    }

    fn render_controls(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_locale_filters = matches!(
            self.scope,
            HistoryScope::Locale { .. } | HistoryScope::Workspace { .. }
        );
        let show_all = !self.edited_only;
        let show_all_toggle = with_tooltip(
            "history.filter.show-all.tip",
            t(keys::TOOLTIP_HISTORY_FILTER_SHOW_ALL),
            Button::new("history.filter.show-all")
                .accessibility_id("history.filter.show-all")
                .accessibility_label(t(keys::HISTORY_FILTER_SHOW_ALL))
                .xsmall()
                .label(t(keys::HISTORY_FILTER_SHOW_ALL))
                .map(|b| if show_all { b.primary() } else { b.ghost() })
                .on_click(cx.listener(|this, _ev, _window, cx| {
                    let next = !this.edited_only;
                    this.set_edited_only(next, cx);
                    cx.emit(HistoryPanelEvent::SetEditedOnly(next));
                })),
        );

        let selected_filter_ix = match self.filter {
            HistoryFilter::All | HistoryFilter::Comments => 0,
            HistoryFilter::Messages => 1,
            HistoryFilter::Documents => 2,
            HistoryFilter::Notes => 3,
            HistoryFilter::Terms => 4,
        };

        let tabs_row = if show_locale_filters {
            div()
                .id("history-filter-tabs-wrap")
                .test_support()
                .w_full()
                .child(
                    TabBar::new("history-filter-tabs")
                        .underline()
                        .xsmall()
                        .selected_index(selected_filter_ix)
                        .on_click(cx.listener(|this, ix: &usize, _window, cx| {
                            let filter = match *ix {
                                1 => HistoryFilter::Messages,
                                2 => HistoryFilter::Documents,
                                3 => HistoryFilter::Notes,
                                4 => HistoryFilter::Terms,
                                _ => HistoryFilter::All,
                            };
                            this.set_filter(filter, cx);
                            cx.emit(HistoryPanelEvent::SetFilter(filter));
                        }))
                        .child(
                            Tab::new()
                                .accessibility_id("history.filter.all")
                                .aria_label(t(keys::HISTORY_FILTER_ALL))
                                .tooltip(text_tooltip(t(keys::TOOLTIP_HISTORY_FILTER_ALL)))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .label(t(keys::HISTORY_FILTER_ALL)),
                        )
                        .child(
                            Tab::new()
                                .accessibility_id("history.filter.messages")
                                .aria_label(t(keys::HISTORY_FILTER_MESSAGES))
                                .tooltip(text_tooltip(t(keys::TOOLTIP_HISTORY_FILTER_MESSAGES)))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .label(t(keys::HISTORY_FILTER_MESSAGES)),
                        )
                        .child(
                            Tab::new()
                                .accessibility_id("history.filter.documents")
                                .aria_label(t(keys::HISTORY_FILTER_DOCUMENTS))
                                .tooltip(text_tooltip(t(keys::TOOLTIP_HISTORY_FILTER_DOCUMENTS)))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .label(t(keys::HISTORY_FILTER_DOCUMENTS)),
                        )
                        .child(
                            Tab::new()
                                .accessibility_id("history.filter.notes")
                                .aria_label(t(keys::HISTORY_FILTER_NOTES))
                                .tooltip(text_tooltip(t(keys::TOOLTIP_HISTORY_FILTER_NOTES)))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .label(t(keys::HISTORY_FILTER_NOTES)),
                        )
                        .child(
                            Tab::new()
                                .accessibility_id("history.filter.terms")
                                .aria_label(t(keys::HISTORY_FILTER_TERMS))
                                .tooltip(text_tooltip(t(keys::TOOLTIP_HISTORY_FILTER_TERMS)))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .label(t(keys::HISTORY_FILTER_TERMS)),
                        )
                        .suffix(show_all_toggle),
                )
                .into_any_element()
        } else {
            h_flex()
                .w_full()
                .items_center()
                .justify_end()
                .child(show_all_toggle)
                .into_any_element()
        };

        let search_focused = self
            .search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let locale_focused = self
            .locale_select
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let filter_border = if search_focused || locale_focused {
            cx.theme().ring
        } else {
            cx.theme().input
        };
        let filter_bar = h_flex()
            .id("history-filter-bar")
            .w_full()
            .items_center()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(filter_border)
            .bg(cx.theme().background)
            .child(
                div()
                    .id("history-search-wrap")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Input::new(&self.search_input)
                            .accessibility_id("history.search-input")
                            .appearance(false)
                            .xsmall()
                            .cleanable(true)
                            .prefix(
                                Icon::new(IconName::Search)
                                    .xsmall()
                                    .text_color(cx.theme().muted_foreground),
                            ),
                    ),
            )
            .when_some(self.render_locale_select(), |bar, loc_sel| {
                bar.child(
                    div()
                        .w(px(1.))
                        .h(px(16.))
                        .flex_shrink_0()
                        .bg(cx.theme().border),
                )
                .child(loc_sel)
            });

        v_flex()
            .w_full()
            .px_3()
            .pt_1()
            .pb_2()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(tabs_row)
            .child(filter_bar)
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        if self.has_more
            && !self.is_loading_more
            && ix + LOAD_MORE_LOOKAHEAD >= self.visible_rows.len()
        {
            self.is_loading_more = true;
            let entity = cx.entity().clone();
            cx.defer(move |cx| {
                entity.update(cx, |_this, cx| {
                    cx.emit(HistoryPanelEvent::LoadMore);
                    cx.notify();
                });
            });
        }
        let Some(visible) = self.visible_rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        if matches!(visible, VisibleHistoryRow::LoadingMore) {
            return h_flex()
                .id("history-loading-more-row")
                .w_full()
                .py_3()
                .items_center()
                .justify_center()
                .gap_2()
                .child(Spinner::new().xsmall().color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::HISTORY_LOADING_MORE)),
                )
                .into_any_element();
        }
        let (is_child, older_count, is_expanded) = match &visible {
            VisibleHistoryRow::Primary {
                older_count,
                is_expanded,
                ..
            } => (false, *older_count, *is_expanded),
            VisibleHistoryRow::Child { .. } | VisibleHistoryRow::LoadingMore => (true, 0, false),
        };
        let Some(row) = visible.item().cloned() else {
            return div().into_any_element();
        };
        let key_label = row.display_key();
        let file_label = row.file_label().to_string();
        let author = row.author_label().to_string();
        let timestamp = format_history_timestamp(row.created_at());
        let action_label = action_badge_label(row.action());
        let kind_label = kind_badge_label(row.kind());
        let raw_val = row.value().map(str::to_string);
        let raw_prev = row.previous_value().map(str::to_string);
        let preview_val = raw_val.as_deref().map(format_row_preview);
        let prev_val = raw_prev.as_deref().map(format_row_preview);
        let is_deleted = row.action() == HistoryChangeAction::Deleted;
        let copy_text = raw_val.or(raw_prev).unwrap_or_default();
        let open_file_target = match &row {
            HistoryRowItem::Locale(item) => Some((
                None,
                item.locale.clone(),
                item.file_path.clone(),
                item.entry_key.clone(),
            )),
            HistoryRowItem::WorkspaceLocale(ws) => Some((
                Some(ws.project_root.clone()),
                ws.item.locale.clone(),
                ws.item.file_path.clone(),
                ws.item.entry_key.clone(),
            )),
            HistoryRowItem::Glossary(_) => None,
        };
        let show_locale_badge = matches!(
            &self.scope,
            HistoryScope::Locale { locale: None, .. }
                | HistoryScope::Workspace { locale: None, .. }
        );
        let item_locale_badge = show_locale_badge
            .then(|| row.locale_tag().map(str::to_string))
            .flatten();
        let view_entity = cx.entity().clone();
        let action_color = match row.action() {
            HistoryChangeAction::Added => cx.theme().green,
            HistoryChangeAction::Modified => cx.theme().primary,
            HistoryChangeAction::Deleted => cx.theme().danger,
        };
        // Show previous text as muted strikethrough on primary rows (and on deleted child rows).
        let strikethrough_preview = if !is_child || is_deleted {
            prev_val
        } else {
            None
        };
        let expandable = !is_child && older_count > 0;
        let chevron = if is_expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };

        let is_current_live = !is_child && !is_deleted;
        let revert_disabled = self.is_busy || self.readonly || is_current_live;
        let can_compare = !is_current_live && !matches!(row, HistoryRowItem::Glossary(_));
        let primary_header = (!is_child).then(|| {
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .items_center()
                        .gap_1()
                        .when(expandable, |el| {
                            el.child(
                                Icon::new(chevron)
                                    .xsmall()
                                    .text_color(cx.theme().muted_foreground),
                            )
                        })
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(key_label.clone()),
                        )
                        .when(expandable, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("({})", older_count + 1)),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .flex_shrink_0()
                        .when_some(item_locale_badge, |el, loc| {
                            el.child(
                                div()
                                    .px_1()
                                    .rounded(px(3.))
                                    .bg(cx.theme().secondary)
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(loc),
                            )
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(kind_label),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(action_color)
                                .child(action_label.clone()),
                        ),
                )
        });

        v_flex()
            .id(SharedString::from(format!("history-row-{ix}")))
            .accessibility_id(format!("history.row.{ix}"))
            .aria_label(format!("{key_label} ({action_label}) — {file_label}"))
            .w_full()
            .when(is_child, |el| {
                el.pl_6()
                    .pr_3()
                    .py_1p5()
                    .bg(cx.theme().secondary.opacity(0.35))
            })
            .when(!is_child, |el| el.px_3().py_2())
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(expandable, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.toggle_group_at_row(ix, cx);
                    }))
            })
            .hover(|s| s.bg(cx.theme().list_hover))
            .children(primary_header)
            .when_some(preview_val, |el, val| {
                el.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .when(!is_child, |d| d.text_sm().font_medium())
                        .when(is_child, |d| d.text_xs())
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(val),
                )
            })
            .when_some(strikethrough_preview, |el, old| {
                el.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .line_through()
                        .truncate()
                        .child(old),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        h_flex()
                            .gap_1p5()
                            .min_w_0()
                            .flex_1()
                            .child(div().truncate().child(file_label))
                            .child("·")
                            .child(div().truncate().child(author)),
                    )
                    .child(div().flex_shrink_0().child(timestamp)),
            )
            .context_menu(move |menu, _window, _cx| {
                build_row_context_menu(
                    menu,
                    view_entity.clone(),
                    ix,
                    is_deleted,
                    revert_disabled,
                    can_compare,
                    open_file_target.clone(),
                    copy_text.clone(),
                )
            })
            .into_any_element()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_row_context_menu(
    menu: PopupMenu,
    view_entity: Entity<HistoryPanelView>,
    ix: usize,
    is_deleted: bool,
    revert_disabled: bool,
    can_compare: bool,
    open_file_target: Option<(Option<PathBuf>, String, String, String)>,
    copy_text: String,
) -> PopupMenu {
    let revert_label = if is_deleted {
        t(keys::HISTORY_CTX_RESTORE_DELETED)
    } else {
        t(keys::HISTORY_CTX_REVERT)
    };
    let view_cmp = view_entity.clone();
    let mut menu = menu;
    if can_compare {
        menu = menu.item(
            PopupMenuItem::new(t(keys::HISTORY_CTX_COMPARE_CURRENT))
                .icon(IconName::Eye)
                .on_click(move |_, _window, cx| {
                    view_cmp.update(cx, |this, cx| {
                        this.trigger_compare_row(ix, cx);
                    });
                }),
        );
    }
    let view_rev = view_entity.clone();
    menu = menu.item(
        PopupMenuItem::new(revert_label)
            .icon(IconName::Undo2)
            .disabled(revert_disabled)
            .on_click(move |_, _window, cx| {
                view_rev.update(cx, |this, cx| {
                    this.trigger_revert_row(ix, cx);
                });
            }),
    );
    if let Some((project_root, locale, rel_path, entry_key)) = open_file_target {
        let view_open = view_entity.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::HISTORY_CTX_OPEN_FILE))
                .icon(IconName::FileText)
                .on_click(move |_, _window, cx| {
                    view_open.update(cx, |_this, cx| {
                        cx.emit(HistoryPanelEvent::OpenFile {
                            project_root: project_root.clone(),
                            locale: locale.clone(),
                            rel_path: rel_path.clone(),
                            entry_key: entry_key.clone(),
                        });
                    });
                }),
        );
    }
    menu.item(
        PopupMenuItem::new(t(keys::HISTORY_CTX_COPY_VALUE))
            .icon(IconName::Copy)
            .on_click(move |_, _window, cx| {
                view_entity.update(cx, |this, cx| {
                    this.trigger_copy_row(ix, copy_text.clone(), cx);
                });
            }),
    )
}

fn format_locale_entry_key(item: &LocaleHistoryItem) -> String {
    match (item.kind, item.attribute_name.as_deref()) {
        (HistoryItemKind::Attribute, Some(attr)) => format!("{}.{attr}", item.entry_key),
        (HistoryItemKind::Term, _) => format!("-{}", item.entry_key),
        _ => item.entry_key.clone(),
    }
}

impl Render for HistoryPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_locale_select_if_needed(window, cx);
        if self.pending_sync_search_input {
            self.pending_sync_search_input = false;
            let val = self.search_query.clone();
            self.search_input.update(cx, |state, cx| {
                state.set_value(val, window, cx);
            });
        }
        let has_raw_items = !self.locale_items.is_empty()
            || !self.workspace_items.is_empty()
            || !self.glossary_items.is_empty();
        let empty_message = match &self.scope {
            HistoryScope::None => Some(t(keys::HISTORY_EMPTY_NO_CONTEXT)),
            _ if !has_raw_items => Some(t(keys::HISTORY_EMPTY_NO_ITEMS)),
            _ if self.visible_rows.is_empty() => Some(t(keys::HISTORY_EMPTY_NO_MATCHES)),
            _ => None,
        };

        let view = cx.entity().clone();
        v_flex()
            .id("history-panel")
            .accessibility_id("history.panel")
            .aria_label(t(keys::HISTORY_PANEL_TITLE))
            .size_full()
            .bg(cx.theme().sidebar)
            .border_l_1()
            .border_color(cx.theme().border)
            .child(self.render_header(cx))
            .when(!matches!(self.scope, HistoryScope::None), |el| {
                el.child(self.render_controls(window, cx))
            })
            .child(if self.is_loading_initial {
                v_flex()
                    .id("history-loading-preloader")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .px_4()
                    .child(Spinner::new().small().color(cx.theme().primary))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .text_center()
                            .child(t(keys::HISTORY_LOADING)),
                    )
                    .into_any_element()
            } else if let Some(msg) = empty_message {
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .px_4()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .text_center()
                            .child(msg),
                    )
                    .into_any_element()
            } else {
                div()
                    .id("history-list-container")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        list(self.list_state.clone(), move |ix, _window, cx| {
                            view.update(cx, |this, cx| this.render_row(ix, cx))
                        })
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.list_state)
                    .into_any_element()
            })
    }
}

fn action_badge_label(action: HistoryChangeAction) -> String {
    match action {
        HistoryChangeAction::Added => t(keys::HISTORY_ACTION_ADDED),
        HistoryChangeAction::Modified => t(keys::HISTORY_ACTION_MODIFIED),
        HistoryChangeAction::Deleted => t(keys::HISTORY_ACTION_DELETED),
    }
}

fn kind_badge_label(kind: HistoryItemKind) -> String {
    match kind {
        HistoryItemKind::Message => t(keys::HISTORY_KIND_MESSAGE),
        HistoryItemKind::Attribute => t(keys::HISTORY_KIND_ATTRIBUTE),
        HistoryItemKind::Term => t(keys::HISTORY_KIND_TERM),
        HistoryItemKind::Comment => t(keys::HISTORY_KIND_COMMENT),
        HistoryItemKind::ResourceComment => t(keys::HISTORY_KIND_RESOURCE_COMMENT),
        HistoryItemKind::Document => t(keys::HISTORY_KIND_DOCUMENT),
        HistoryItemKind::Note => t(keys::HISTORY_BADGE_NOTE),
        HistoryItemKind::GlossaryTerm => t(keys::HISTORY_KIND_GLOSSARY_TERM),
        HistoryItemKind::GlossaryTranslation => t(keys::HISTORY_KIND_GLOSSARY_TRANSLATION),
    }
}

fn format_row_preview(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut lines = trimmed.lines();
    let first_line = lines.next().unwrap_or("").trim_end();
    let has_more_lines = lines.any(|l| !l.trim().is_empty());
    let mut chars = first_line.chars();
    let snippet: String = chars.by_ref().take(160).collect();
    let truncated = chars.next().is_some();
    if (has_more_lines || truncated) && !snippet.ends_with('…') {
        format!("{snippet}…")
    } else {
        snippet
    }
}
