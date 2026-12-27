//! Center-pane CAT Glossary Editor view for Protected Terms, Terminology and Forbidden Terms.

use crate::i18n::{keys, t};
use crate::with_tooltip;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, SelectAll};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListOffset, ListState,
    Modifiers, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, list, px,
};
use polyglot_lib::{
    GlossaryKind, GlossaryRecord, GlossaryScope, GlossaryTermRecord, GlossaryTermUpsert,
    TranslationStore,
};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

/// Vertical overdraw (in pixels) pre-rendered above and below the visible viewport.
const LIST_OVERDRAW_PX: f32 = 400.0;

/// Debounce delay before materializing glossary edits to `glossaries/*.json` on disk.
const MATERIALIZE_DEBOUNCE_MS: u64 = 300;

/// Cumulative target locales available for each glossary scope.
#[derive(Debug, Clone, Default)]
pub struct GlossaryScopeLocales {
    /// Target locales configured for the active project.
    pub project: Vec<String>,
    /// Target locales aggregated across projects in the active workspace.
    pub workspace: Vec<String>,
    /// Target locales available globally across known projects.
    pub global: Vec<String>,
}

/// Normalizes, deduplicates (case-insensitively) and sorts target locales for a glossary scope,
/// excluding `source_locale` while preserving any `extra_locales` already present on a term.
#[doc(hidden)]
pub fn collect_scope_target_locales(
    scope_locales: &GlossaryScopeLocales,
    scope: GlossaryScope,
    source_locale: &str,
    extra_locales: impl IntoIterator<Item = String>,
) -> Vec<String> {
    let base = match scope {
        GlossaryScope::Project => &scope_locales.project,
        GlossaryScope::Workspace => &scope_locales.workspace,
        GlossaryScope::Global => &scope_locales.global,
    };
    let source_lower = source_locale.trim().to_ascii_lowercase();
    let mut by_lower: BTreeMap<String, String> = BTreeMap::new();
    for raw in base.iter().cloned().chain(extra_locales) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if !source_lower.is_empty() && lower == source_lower {
            continue;
        }
        by_lower.entry(lower).or_insert_with(|| trimmed.to_string());
    }
    by_lower.into_values().collect()
}

/// Events emitted by [`GlossaryView`] back to [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlossaryViewEvent {
    /// Emitted when a glossary or its terms are created, updated or deleted.
    GlossariesChanged,
    /// Emitted when the user requests creating a new glossary.
    RequestNewGlossary,
    /// Emitted when the user clicks a term (or chooses Edit term) to open the Term editor split panel.
    EditTerm {
        /// Identifier of the glossary containing the term.
        glossary_id: String,
        /// Identifier of the term to edit.
        term_id: String,
    },
    /// Emitted when the user chooses "Delete selected terms" with multiple terms selected.
    DeleteTerms {
        /// Identifier of the glossary containing the selected terms.
        glossary_id: String,
        /// Display name of the glossary for confirmation copy.
        glossary_name: String,
        /// Selected term texts in visible list order.
        terms: Vec<String>,
    },
    /// Emitted when the active glossary's scope changes so an open Term editor can sync target locales.
    ScopeChanged {
        /// Identifier of the updated glossary.
        glossary_id: String,
    },
    /// Emitted when the user scrolls the glossary terms list so UI state persistence can save the offset.
    ScrollChanged,
}

/// Center-pane editor for inspecting and managing a single CAT glossary's terms.
pub struct GlossaryView {
    focus_handle: FocusHandle,
    project_root: Option<PathBuf>,
    workspace_root: Option<PathBuf>,
    scope_locales: GlossaryScopeLocales,
    glossary: Option<GlossaryRecord>,
    terms: Vec<GlossaryTermRecord>,
    list_state: ListState,
    pending_scroll_restore: Option<ListOffset>,
    last_emitted_scroll: ListOffset,
    filter_input: Entity<InputState>,
    new_term_input: Entity<InputState>,
    new_def_input: Entity<InputState>,
    new_replacement_input: Entity<InputState>,
    filter_query: String,
    selected_terms: HashSet<String>,
    selection_anchor: Option<String>,
    status_message: Option<String>,
    pending_materialize: HashSet<String>,
    materialize_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

fn materialize_glossary_ids(ids: impl IntoIterator<Item = String>) {
    let ids: Vec<String> = ids.into_iter().collect();
    if ids.is_empty() {
        return;
    }
    if let Ok(mut store) = TranslationStore::open_default() {
        for gid in ids {
            let _ = store.materialize_glossary(&gid);
        }
    }
}

impl Drop for GlossaryView {
    fn drop(&mut self) {
        materialize_glossary_ids(self.pending_materialize.drain());
    }
}

impl Focusable for GlossaryView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<GlossaryViewEvent> for GlossaryView {}

impl GlossaryView {
    /// Creates a new [`GlossaryView`] with empty state and initialized inputs.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let filter_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::GLOSSARY_FILTER_PLACEHOLDER))
        });
        let new_term_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(t(keys::GLOSSARY_TERM_PLACEHOLDER)));
        let new_def_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(keys::GLOSSARY_DEF_PLACEHOLDER)));
        let new_replacement_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::GLOSSARY_REPLACEMENT_PLACEHOLDER))
        });

        let filter_sub = cx.subscribe_in(&filter_input, window, Self::on_filter_event);
        let term_sub = cx.subscribe_in(&new_term_input, window, Self::on_add_term_enter);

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
            focus_handle,
            project_root: None,
            workspace_root: None,
            scope_locales: GlossaryScopeLocales::default(),
            glossary: None,
            terms: Vec::new(),
            list_state,
            pending_scroll_restore: None,
            last_emitted_scroll: ListOffset::default(),
            filter_input,
            new_term_input,
            new_def_input,
            new_replacement_input,
            filter_query: String::new(),
            selected_terms: HashSet::new(),
            selection_anchor: None,
            status_message: None,
            pending_materialize: HashSet::new(),
            materialize_task: None,
            _subscriptions: vec![filter_sub, term_sub],
        }
    }

    /// Loads the glossary with `glossary_id` and its terms from the translation store.
    pub fn load_glossary(
        &mut self,
        project_root: Option<PathBuf>,
        workspace_root: Option<PathBuf>,
        mut scope_locales: GlossaryScopeLocales,
        glossary_id: &str,
        cx: &mut Context<Self>,
    ) {
        let same_glossary = self.glossary.as_ref().is_some_and(|g| g.id == glossary_id);
        let prev_scroll = self.list_state.logical_scroll_top();
        let prev_len = self.list_state.item_count();
        self.project_root = project_root;
        self.workspace_root = workspace_root;
        self.status_message = None;
        if let Ok(store) = TranslationStore::open_default() {
            if let Ok(db_locales) = store.list_all_project_locales() {
                scope_locales.global.extend(db_locales);
            }
            self.glossary = store.get_glossary(glossary_id).ok().flatten();
            if self.workspace_root.is_none()
                && let Some(ws) = self
                    .glossary
                    .as_ref()
                    .and_then(|g| g.workspace_root.as_deref())
            {
                self.workspace_root = Some(PathBuf::from(ws));
            }
            self.terms = store
                .list_glossary_terms(
                    glossary_id,
                    (!self.filter_query.trim().is_empty()).then_some(self.filter_query.as_str()),
                )
                .unwrap_or_default();
        }
        self.scope_locales = scope_locales;
        if same_glossary {
            self.prune_selection_to_visible();
            let preserve = self.pending_scroll_restore.unwrap_or(prev_scroll);
            self.sync_list_preserving_scroll(prev_len, preserve, None);
        } else {
            self.selected_terms.clear();
            self.selection_anchor = None;
            self.pending_scroll_restore = None;
            self.last_emitted_scroll = ListOffset::default();
            self.list_state.reset(self.terms.len());
        }
        cx.notify();
    }

    fn clamp_scroll_offset(&self, offset: ListOffset) -> Option<ListOffset> {
        let len = self.terms.len();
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

    /// Returns the current logical scroll offset of the glossary term list.
    pub fn scroll_offset(&self) -> ListOffset {
        self.pending_scroll_restore
            .unwrap_or_else(|| self.list_state.logical_scroll_top())
    }

    fn handle_scroll_change(&mut self, cx: &mut Context<Self>) {
        if self.pending_scroll_restore.is_some() {
            return;
        }
        let current = self.list_state.logical_scroll_top();
        if current != self.last_emitted_scroll {
            self.last_emitted_scroll = current;
            cx.emit(GlossaryViewEvent::ScrollChanged);
        }
    }

    /// Scrolls the glossary term list to `offset`.
    pub fn scroll_to_offset(&mut self, offset: ListOffset) {
        self.pending_scroll_restore = None;
        self.last_emitted_scroll = offset;
        self.list_state.scroll_to(offset);
    }

    /// Schedules restoring `offset` once the glossary term list has items and completes layout
    /// (surviving background DB reloads during startup).
    pub fn restore_scroll_offset(&mut self, offset: ListOffset) {
        self.pending_scroll_restore = Some(offset);
        self.last_emitted_scroll = offset;
        if let Some(clamped) = self.clamp_scroll_offset(offset) {
            self.list_state.scroll_to(clamped);
        }
    }

    fn flush_pending_scroll_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.pending_scroll_restore else {
            return;
        };
        let Some(clamped) = self.clamp_scroll_offset(target) else {
            return;
        };
        self.list_state.scroll_to(clamped);
        self.last_emitted_scroll = clamped;
        let weak = cx.entity().downgrade();
        window.defer(cx, move |_, cx| {
            let _ = weak.update(cx, |this, _| {
                this.pending_scroll_restore = None;
            });
        });
    }

    /// Populates the view directly from in-memory glossary records without touching the default
    /// SQLite store. Intended for headless screenshot capture and deterministic UI tests.
    pub fn load_fixture(
        &mut self,
        project_root: Option<PathBuf>,
        workspace_root: Option<PathBuf>,
        glossary: GlossaryRecord,
        terms: Vec<GlossaryTermRecord>,
        cx: &mut Context<Self>,
    ) {
        self.project_root = project_root;
        self.workspace_root = workspace_root;
        self.status_message = None;
        self.filter_query.clear();
        self.selected_terms.clear();
        self.selection_anchor = None;
        self.glossary = Some(glossary);
        self.terms = terms;
        self.list_state.reset(self.terms.len());
        cx.notify();
    }

    /// Returns the currently loaded glossary record, if any.
    pub fn glossary(&self) -> Option<&GlossaryRecord> {
        self.glossary.as_ref()
    }

    /// Returns the currently visible (filtered) terms in display order.
    pub fn visible_terms(&self) -> &[GlossaryTermRecord] {
        &self.terms
    }

    /// Returns the cumulative target locales known for this glossary's scopes.
    pub fn scope_locales(&self) -> &GlossaryScopeLocales {
        &self.scope_locales
    }

    /// Returns the set of currently selected term identifiers.
    pub fn selected_term_ids(&self) -> &HashSet<String> {
        &self.selected_terms
    }

    /// Selects a single term (updating the anchor) and scrolls to reveal it if present.
    pub fn set_selected_term(&mut self, term_id: Option<String>, cx: &mut Context<Self>) {
        self.selected_terms.clear();
        if let Some(id) = term_id {
            if let Some(ix) = self.terms.iter().position(|t| t.id == id) {
                self.list_state.scroll_to_reveal_item(ix);
            }
            self.selected_terms.insert(id.clone());
            self.selection_anchor = Some(id);
        } else {
            self.selection_anchor = None;
        }
        cx.notify();
    }

    /// Clears all selected terms and resets the selection anchor.
    pub fn clear_term_selection(&mut self, cx: &mut Context<Self>) {
        if !self.selected_terms.is_empty() || self.selection_anchor.is_some() {
            self.selected_terms.clear();
            self.selection_anchor = None;
            cx.notify();
        }
    }

    /// Selects every term currently visible under the active filter.
    pub fn select_all_visible_terms(&mut self, cx: &mut Context<Self>) {
        if self.terms.is_empty() {
            return;
        }
        self.selected_terms = self.terms.iter().map(|t| t.id.clone()).collect();
        if self.selection_anchor.is_none() {
            self.selection_anchor = self.terms.first().map(|t| t.id.clone());
        }
        cx.notify();
    }

    /// Handles a term row click with optional Shift (range) or Ctrl/Cmd (toggle) modifiers.
    pub fn handle_term_row_click(
        &mut self,
        term_id: String,
        mods: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let toggle_mod = mods.control || mods.platform;

        if mods.shift {
            let clicked_pos = self.terms.iter().position(|t| t.id == term_id);
            let anchor_pos = self
                .selection_anchor
                .as_ref()
                .and_then(|anchor| self.terms.iter().position(|t| &t.id == anchor));
            if let (Some(a), Some(b)) = (anchor_pos, clicked_pos) {
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                if !toggle_mod {
                    self.selected_terms.clear();
                }
                for term in &self.terms[lo..=hi] {
                    self.selected_terms.insert(term.id.clone());
                }
            } else {
                if !toggle_mod {
                    self.selected_terms.clear();
                }
                self.selected_terms.insert(term_id.clone());
                self.selection_anchor = Some(term_id);
            }
            cx.notify();
            return;
        }

        if toggle_mod {
            if !self.selected_terms.remove(&term_id) {
                self.selected_terms.insert(term_id.clone());
            }
            self.selection_anchor = Some(term_id);
            cx.notify();
            return;
        }

        self.selected_terms.clear();
        self.selected_terms.insert(term_id.clone());
        self.selection_anchor = Some(term_id.clone());
        if let Some(glossary_id) = self.glossary.as_ref().map(|g| g.id.clone()) {
            cx.emit(GlossaryViewEvent::EditTerm {
                glossary_id,
                term_id,
            });
        }
        cx.notify();
    }

    fn selected_term_texts_in_order(&self) -> Vec<String> {
        self.terms
            .iter()
            .filter(|t| self.selected_terms.contains(&t.id))
            .map(|t| t.term.clone())
            .collect()
    }

    fn prune_selection_to_visible(&mut self) {
        if self.selected_terms.is_empty() && self.selection_anchor.is_none() {
            return;
        }
        let visible: HashSet<&str> = self.terms.iter().map(|t| t.id.as_str()).collect();
        self.selected_terms
            .retain(|id| visible.contains(id.as_str()));
        if self
            .selection_anchor
            .as_ref()
            .is_some_and(|a| !visible.contains(a.as_str()))
        {
            self.selection_anchor = None;
        }
    }

    fn any_text_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.filter_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self
                .new_term_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .new_def_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .new_replacement_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.any_text_input_focused(window, cx) {
            return;
        }
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if key.eq_ignore_ascii_case("a")
            && (mods.platform || mods.control)
            && !mods.alt
            && !mods.shift
            && !mods.function
        {
            self.select_all_visible_terms(cx);
            cx.stop_propagation();
            return;
        }
        if key == "escape" && !self.selected_terms.is_empty() {
            self.clear_term_selection(cx);
            cx.stop_propagation();
        }
    }

    /// Scrolls the glossary list to the matching term (clearing any active filter if needed) and
    /// selects it.
    pub fn scroll_to_term(
        &mut self,
        term_id: Option<&str>,
        term_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let find_ix = |terms: &[GlossaryTermRecord]| {
            term_id
                .and_then(|id| terms.iter().position(|t| t.id == id))
                .or_else(|| terms.iter().position(|t| t.term == term_text))
        };

        let mut target_ix = find_ix(&self.terms);
        if target_ix.is_none() && !self.filter_query.trim().is_empty() {
            self.filter_query.clear();
            self.filter_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            if let Some(glossary_id) = self.glossary.as_ref().map(|g| g.id.clone())
                && let Ok(store) = TranslationStore::open_default()
            {
                self.terms = store
                    .list_glossary_terms(&glossary_id, None)
                    .unwrap_or_default();
                self.list_state.reset(self.terms.len());
                target_ix = find_ix(&self.terms);
            }
        }

        if let Some(ix) = target_ix {
            let id = self.terms[ix].id.clone();
            self.selected_terms.clear();
            self.selected_terms.insert(id.clone());
            self.selection_anchor = Some(id);
            self.list_state.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: px(0.),
            });
            cx.notify();
        }
    }

    fn sync_list_preserving_scroll(
        &mut self,
        prev_len: usize,
        prev_scroll: ListOffset,
        removed_ix: Option<usize>,
    ) {
        let new_len = self.terms.len();
        if let Some(ix) = removed_ix
            && ix < prev_len
            && new_len + 1 == prev_len
        {
            self.list_state.splice(ix..(ix + 1), 0);
            return;
        }
        self.list_state.splice(0..prev_len, new_len);
        if new_len > 0 {
            let target = if prev_scroll.item_ix < new_len {
                prev_scroll
            } else {
                ListOffset {
                    item_ix: new_len - 1,
                    offset_in_item: px(0.),
                }
            };
            self.list_state.scroll_to(target);
        }
    }

    /// Reloads the currently displayed glossary and its terms from the store.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(g) = self.glossary.clone() {
            self.load_glossary(
                self.project_root.clone(),
                self.workspace_root.clone(),
                self.scope_locales.clone(),
                &g.id,
                cx,
            );
        }
    }

    fn schedule_glossary_materialize(&mut self, glossary_id: String, cx: &mut Context<Self>) {
        self.pending_materialize.insert(glossary_id);
        self.materialize_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(MATERIALIZE_DEBOUNCE_MS))
                .await;
            let ids: Vec<String> = this
                .update(cx, |view, _| {
                    view.pending_materialize.drain().collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return;
            }
            cx.background_executor()
                .spawn(async move {
                    materialize_glossary_ids(ids);
                })
                .await;
        }));
    }

    fn on_filter_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change) {
            self.filter_query = state.read(cx).value().to_string();
            self.reload(cx);
            self.list_state.reset(self.terms.len());
            cx.notify();
        }
    }

    fn on_add_term_enter(
        &mut self,
        _state: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::PressEnter { .. }) {
            self.add_new_term(window, cx);
        }
    }

    fn add_new_term(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(glossary) = self.glossary.clone() else {
            return;
        };
        let term = self.new_term_input.read(cx).value().trim().to_string();
        if term.is_empty() {
            return;
        }
        let def = self.new_def_input.read(cx).value().trim().to_string();
        let repl = self
            .new_replacement_input
            .read(cx)
            .value()
            .trim()
            .to_string();

        let upsert = GlossaryTermUpsert {
            term,
            definition: (!def.is_empty()).then_some(def),
            replacement: (!repl.is_empty()).then_some(repl),
            ..GlossaryTermUpsert::default()
        };

        if let Ok(mut store) = TranslationStore::open_default() {
            if let Err(err) = store.upsert_glossary_terms_deferred(&glossary.id, &[upsert], None) {
                self.status_message = Some(err.to_string());
            } else {
                self.schedule_glossary_materialize(glossary.id.clone(), cx);
                self.new_term_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.new_def_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.new_replacement_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.reload(cx);
                cx.emit(GlossaryViewEvent::GlossariesChanged);
            }
        }
        cx.notify();
    }

    fn delete_term(&mut self, term_text: String, cx: &mut Context<Self>) {
        let Some(glossary) = self.glossary.clone() else {
            return;
        };
        let prev_scroll = self.list_state.logical_scroll_top();
        let prev_len = self.list_state.item_count();
        let removed_ix = self.terms.iter().position(|t| t.term == term_text);
        if let Ok(mut store) = TranslationStore::open_default() {
            let _ = store.delete_glossary_terms_deferred(&glossary.id, &[term_text], None);
            self.schedule_glossary_materialize(glossary.id.clone(), cx);
            self.terms = store
                .list_glossary_terms(
                    &glossary.id,
                    (!self.filter_query.trim().is_empty()).then_some(self.filter_query.as_str()),
                )
                .unwrap_or_default();
            self.prune_selection_to_visible();
            self.sync_list_preserving_scroll(prev_len, prev_scroll, removed_ix);
            cx.notify();
            cx.emit(GlossaryViewEvent::GlossariesChanged);
        }
    }

    fn change_scope(&mut self, scope: GlossaryScope, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(glossary) = self.glossary.as_ref() else {
            return;
        };
        if glossary.scope() == scope {
            return;
        }
        let Ok(mut store) = TranslationStore::open_default() else {
            return;
        };
        let glossary_id = glossary.id.clone();
        self.pending_materialize.remove(&glossary_id);
        let project_id = if scope == GlossaryScope::Project {
            self.project_root
                .as_deref()
                .and_then(|root| store.get_project_by_root(root).ok().flatten())
                .map(|p| p.id)
        } else {
            None
        };
        let ws_root = if scope == GlossaryScope::Workspace {
            self.workspace_root.as_deref()
        } else {
            None
        };
        match store.set_glossary_scope(&glossary_id, scope, project_id, ws_root) {
            Ok(updated) => {
                self.glossary = Some(updated);
                self.status_message = None;
                cx.emit(GlossaryViewEvent::ScopeChanged { glossary_id });
                cx.emit(GlossaryViewEvent::GlossariesChanged);
            }
            Err(err) => {
                self.status_message = Some(err.to_string());
            }
        }
        cx.notify();
    }

    fn render_scope_switcher(
        &self,
        active_scope: GlossaryScope,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_project = self.project_root.is_some();
        let can_workspace = self.workspace_root.is_some();
        let make_btn = |scope: GlossaryScope,
                        id: &'static str,
                        acc_id: &'static str,
                        label: String,
                        tip: String,
                        cx: &mut Context<Self>| {
            let active = active_scope == scope;
            let btn = Button::new(id)
                .accessibility_id(acc_id)
                .accessibility_label(label.clone())
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.change_scope(scope, window, cx);
                }));
            let btn = if active { btn.primary() } else { btn.ghost() };
            with_tooltip(SharedString::from(format!("{id}-tip")), tip, btn)
        };

        let mut row = h_flex()
            .items_center()
            .gap_0p5()
            .p_0p5()
            .rounded(px(6.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.35));
        if can_project {
            row = row.child(make_btn(
                GlossaryScope::Project,
                "glossary-scope-project",
                "glossary.scope.project",
                t(keys::GLOSSARY_SCOPE_PROJECT),
                t(keys::TOOLTIP_GLOSSARY_SCOPE_PROJECT),
                cx,
            ));
        }
        if can_workspace {
            row = row.child(make_btn(
                GlossaryScope::Workspace,
                "glossary-scope-workspace",
                "glossary.scope.workspace",
                t(keys::GLOSSARY_SCOPE_WORKSPACE),
                t(keys::TOOLTIP_GLOSSARY_SCOPE_WORKSPACE),
                cx,
            ));
        }
        row = row.child(make_btn(
            GlossaryScope::Global,
            "glossary-scope-global",
            "glossary.scope.global",
            t(keys::GLOSSARY_SCOPE_GLOBAL),
            t(keys::TOOLTIP_GLOSSARY_SCOPE_GLOBAL),
            cx,
        ));
        row.into_any_element()
    }

    /// Clears the loaded glossary state if it matches `glossary_id` (e.g. after deletion from the
    /// sidebar tree context menu).
    pub fn clear_if_matching(&mut self, glossary_id: &str, cx: &mut Context<Self>) {
        if self.glossary.as_ref().is_some_and(|g| g.id == glossary_id) {
            self.glossary = None;
            self.terms.clear();
            self.selected_terms.clear();
            self.selection_anchor = None;
            self.list_state.reset(0);
            cx.notify();
        }
    }

    fn render_kind_tag(kind: GlossaryKind) -> Tag {
        match kind {
            GlossaryKind::Protected => Tag::warning()
                .xsmall()
                .child(t(keys::GLOSSARY_KIND_PROTECTED)),
            GlossaryKind::Terminology => Tag::primary()
                .xsmall()
                .child(t(keys::GLOSSARY_KIND_TERMINOLOGY)),
            GlossaryKind::Forbidden => Tag::danger()
                .xsmall()
                .child(t(keys::GLOSSARY_KIND_FORBIDDEN)),
        }
    }

    fn render_virtual_term_row(
        &self,
        ix: usize,
        kind: GlossaryKind,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(term) = self.terms.get(ix) else {
            return div().into_any_element();
        };
        self.render_term_row(ix, kind, term, cx)
    }

    fn render_term_row(
        &self,
        ix: usize,
        kind: GlossaryKind,
        term: &GlossaryTermRecord,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let term_id = term.id.clone();
        let term_id_click = term_id.clone();
        let term_id_menu = term_id.clone();
        let term_for_del = term.term.clone();
        let view_entity = cx.entity().clone();
        let details = if kind == GlossaryKind::Terminology && !term.translations.is_empty() {
            term.translations
                .iter()
                .map(|(loc, tr)| format!("{loc}: {}", tr.translation))
                .collect::<Vec<_>>()
                .join("  ·  ")
        } else {
            term.definition
                .clone()
                .or_else(|| term.notes.clone())
                .unwrap_or_default()
        };

        let is_selected = self.selected_terms.contains(&term_id);
        let selected_bg = cx.theme().primary.opacity(0.12);
        let selected_hover_bg = cx.theme().primary.opacity(0.18);

        h_flex()
            .id(("glossary-term-row", ix))
            .accessibility_id(format!("glossary.term.{ix}"))
            .aria_label(term.term.clone())
            .w_full()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .when(is_selected, |row| {
                row.bg(selected_bg).hover(move |s| s.bg(selected_hover_bg))
            })
            .when(!is_selected, |row| {
                row.hover(|s| s.bg(cx.theme().list_hover))
            })
            .on_click(
                cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                    this.handle_term_row_click(
                        term_id_click.clone(),
                        event.modifiers(),
                        window,
                        cx,
                    );
                }),
            )
            .child(
                div()
                    .w(px(200.))
                    .flex_shrink_0()
                    .text_sm()
                    .font_semibold()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(term.term.clone()),
            )
            .when(kind == GlossaryKind::Forbidden, |row| {
                row.child(
                    div()
                        .w(px(160.))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(term.replacement.clone().unwrap_or_else(|| "—".to_string())),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(details),
            )
            .context_menu(move |menu, _window, cx| {
                let is_multi = {
                    let state = view_entity.read(cx);
                    state.selected_terms.len() > 1 && state.selected_terms.contains(&term_id_menu)
                };
                if is_multi {
                    build_multi_select_context_menu(menu, view_entity.clone())
                } else {
                    build_single_term_context_menu(
                        menu,
                        view_entity.clone(),
                        term_id_menu.clone(),
                        term_for_del.clone(),
                    )
                }
            })
            .into_any_element()
    }
}

fn build_multi_select_context_menu(menu: PopupMenu, view: Entity<GlossaryView>) -> PopupMenu {
    menu.item(
        PopupMenuItem::new(t(keys::GLOSSARY_CTX_DELETE_SELECTED_TERMS))
            .icon(IconName::Trash)
            .danger()
            .on_click(move |_, _window, cx| {
                view.update(cx, |this, cx| {
                    let Some(glossary) = this.glossary.as_ref() else {
                        return;
                    };
                    let terms = this.selected_term_texts_in_order();
                    if !terms.is_empty() {
                        cx.emit(GlossaryViewEvent::DeleteTerms {
                            glossary_id: glossary.id.clone(),
                            glossary_name: glossary.name.clone(),
                            terms,
                        });
                    }
                });
            }),
    )
}

fn build_single_term_context_menu(
    menu: PopupMenu,
    view: Entity<GlossaryView>,
    term_id: String,
    term_text: String,
) -> PopupMenu {
    let view_edit = view.clone();
    let view_del = view;
    menu.item(
        PopupMenuItem::new(t(keys::GLOSSARY_CTX_EDIT_TERM))
            .icon(IconName::Pencil)
            .on_click(move |_, window, cx| {
                let id = term_id.clone();
                view_edit.update(cx, |this, cx| {
                    this.handle_term_row_click(id, Modifiers::none(), window, cx);
                });
            }),
    )
    .item(
        PopupMenuItem::new(t(keys::GLOSSARY_CTX_DELETE_TERM))
            .icon(IconName::Trash)
            .danger()
            .on_click(move |_, _window, cx| {
                let text = term_text.clone();
                view_del.update(cx, |this, cx| {
                    this.delete_term(text, cx);
                });
            }),
    )
}

impl Render for GlossaryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(glossary) = self.glossary.clone() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::GLOSSARY_EMPTY_TERMS)),
                )
                .child(
                    Button::new("glossary-empty-new-btn")
                        .accessibility_id("glossary.empty.new")
                        .accessibility_label(t(keys::GLOSSARY_NEW_BTN))
                        .primary()
                        .small()
                        .icon(IconName::Plus)
                        .label(t(keys::GLOSSARY_NEW_BTN))
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(GlossaryViewEvent::RequestNewGlossary);
                        })),
                )
                .into_any_element();
        };

        let kind = glossary.kind;
        let active_scope = glossary.scope();

        v_flex()
            .id("glossary-view-root")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                if !this.any_text_input_focused(window, cx) {
                    this.select_all_visible_terms(cx);
                }
            }))
            .capture_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .bg(cx.theme().background)
            .child(
                v_flex()
                    .w_full()
                    .px_4()
                    .py_3()
                    .gap_2p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(glossary.name.clone()),
                            )
                            .child(Self::render_kind_tag(kind))
                            .child(self.render_scope_switcher(active_scope, cx)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .child(
                                div().w(px(200.)).child(
                                    Input::new(&self.new_term_input)
                                        .accessibility_id("glossary.add.term")
                                        .xsmall()
                                        .w_full(),
                                ),
                            )
                            .when(kind == GlossaryKind::Forbidden, |row| {
                                row.child(
                                    div().w(px(160.)).child(
                                        Input::new(&self.new_replacement_input)
                                            .accessibility_id("glossary.add.replacement")
                                            .xsmall()
                                            .w_full(),
                                    ),
                                )
                            })
                            .child(
                                div().flex_1().child(
                                    Input::new(&self.new_def_input)
                                        .accessibility_id("glossary.add.definition")
                                        .xsmall()
                                        .w_full(),
                                ),
                            )
                            .child(
                                Button::new("glossary-add-term-btn")
                                    .accessibility_id("glossary.add.submit")
                                    .accessibility_label(t(keys::GLOSSARY_ADD_TERM_BTN))
                                    .primary()
                                    .xsmall()
                                    .icon(IconName::Plus)
                                    .label(t(keys::GLOSSARY_ADD_TERM_BTN))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_new_term(window, cx);
                                    })),
                            )
                            .child(
                                div().w(px(180.)).child(
                                    Input::new(&self.filter_input)
                                        .accessibility_id("glossary.filter")
                                        .xsmall()
                                        .w_full()
                                        .prefix(
                                            Icon::new(IconName::Search)
                                                .xsmall()
                                                .text_color(cx.theme().muted_foreground),
                                        ),
                                ),
                            ),
                    )
                    .when_some(self.status_message.clone(), |col, msg| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(msg),
                        )
                    }),
            )
            .child(if self.terms.is_empty() {
                div()
                    .flex_1()
                    .p_6()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::GLOSSARY_EMPTY_TERMS))
                    .into_any_element()
            } else {
                let view = cx.entity().clone();
                self.flush_pending_scroll_restore(window, cx);
                div()
                    .id("glossary-terms-list")
                    .accessibility_id("glossary.terms.list")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        list(self.list_state.clone(), move |ix, _window, cx| {
                            view.update(cx, |this, cx| this.render_virtual_term_row(ix, kind, cx))
                        })
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.list_state)
                    .into_any_element()
            })
            .into_any_element()
    }
}
