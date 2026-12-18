//! Center-pane CAT Glossary Editor view for Protected Terms, Terminology and Forbidden Terms.

use crate::i18n::{keys, t, tf};
use crate::with_tooltip;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListOffset, ListState,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, list, px,
};
use polyglot_core::{
    GlossaryKind, GlossaryRecord, GlossaryScope, GlossaryTermRecord, GlossaryTermUpsert,
    TranslationStore,
};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

/// Vertical overdraw (in pixels) pre-rendered above and below the visible viewport.
const LIST_OVERDRAW_PX: f32 = 400.0;

/// Cumulative target locales available for each glossary scope.
#[derive(Debug, Clone, Default)]
pub struct GlossaryScopeLocales {
    pub project: Vec<String>,
    pub workspace: Vec<String>,
    pub global: Vec<String>,
}

/// Active inline editor state for a single glossary term row.
struct TermInlineEditor {
    term_ix: usize,
    original_term: String,
    term_input: Entity<InputState>,
    definition_input: Entity<InputState>,
    notes_input: Entity<InputState>,
    replacement_input: Entity<InputState>,
    locale_inputs: Vec<(String, Entity<InputState>)>,
    case_sensitive: bool,
    exact_match: bool,
    _subscriptions: Vec<Subscription>,
}

/// Normalizes, deduplicates (case-insensitively) and sorts target locales for a glossary scope,
/// excluding `source_locale` while preserving any `extra_locales` already present on a term.
fn collect_scope_target_locales(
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
    GlossariesChanged,
    RequestImportGlossary,
    RequestExportGlossary { glossary_id: String, name: String },
    RequestNewGlossary,
    Deleted { glossary_id: String },
}

/// Center-pane editor for inspecting and modifying a single CAT glossary.
pub struct GlossaryView {
    focus_handle: FocusHandle,
    project_root: Option<PathBuf>,
    workspace_root: Option<PathBuf>,
    scope_locales: GlossaryScopeLocales,
    glossary: Option<GlossaryRecord>,
    terms: Vec<GlossaryTermRecord>,
    list_state: ListState,
    editing: Option<TermInlineEditor>,
    filter_input: Entity<InputState>,
    new_term_input: Entity<InputState>,
    new_def_input: Entity<InputState>,
    new_replacement_input: Entity<InputState>,
    filter_query: String,
    highlighted_term_id: Option<String>,
    status_message: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for GlossaryView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<GlossaryViewEvent> for GlossaryView {}

impl GlossaryView {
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

        Self {
            focus_handle,
            project_root: None,
            workspace_root: None,
            scope_locales: GlossaryScopeLocales::default(),
            glossary: None,
            terms: Vec::new(),
            list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            editing: None,
            filter_input,
            new_term_input,
            new_def_input,
            new_replacement_input,
            filter_query: String::new(),
            highlighted_term_id: None,
            status_message: None,
            _subscriptions: vec![filter_sub, term_sub],
        }
    }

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
        self.editing = None;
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
            self.sync_list_preserving_scroll(prev_len, prev_scroll, None);
        } else {
            self.highlighted_term_id = None;
            self.list_state.reset(self.terms.len());
        }
        cx.notify();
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
        self.highlighted_term_id = None;
        self.glossary = Some(glossary);
        self.terms = terms;
        self.list_state.reset(self.terms.len());
        cx.notify();
    }

    /// Scrolls the glossary list to the matching term (clearing any active filter if needed) and
    /// highlights it.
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
            self.highlighted_term_id = Some(self.terms[ix].id.clone());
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

    fn start_editing_term(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(glossary) = self.glossary.clone() else {
            return;
        };
        let Some(term) = self.terms.get(ix).cloned() else {
            return;
        };

        if let Some(prev) = self.editing.take() {
            let prev_ix = prev.term_ix;
            if prev_ix < self.terms.len() {
                self.list_state.remeasure_items(prev_ix..prev_ix + 1);
            }
        }

        let term_input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder(t(keys::GLOSSARY_TERM_PLACEHOLDER));
            input.set_value(term.term.clone(), window, cx);
            input
        });
        let definition_input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder(t(keys::GLOSSARY_DEF_PLACEHOLDER));
            input.set_value(term.definition.clone().unwrap_or_default(), window, cx);
            input
        });
        let notes_input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder(t(keys::GLOSSARY_EDIT_NOTES_PLACEHOLDER));
            input.set_value(term.notes.clone().unwrap_or_default(), window, cx);
            input
        });
        let replacement_input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder(t(keys::GLOSSARY_REPLACEMENT_PLACEHOLDER));
            input.set_value(term.replacement.clone().unwrap_or_default(), window, cx);
            input
        });

        let mut subscriptions = vec![
            cx.subscribe_in(&term_input, window, Self::on_edit_input_enter),
            cx.subscribe_in(&definition_input, window, Self::on_edit_input_enter),
            cx.subscribe_in(&notes_input, window, Self::on_edit_input_enter),
            cx.subscribe_in(&replacement_input, window, Self::on_edit_input_enter),
        ];

        let mut locale_inputs = Vec::new();
        if glossary.kind == GlossaryKind::Terminology {
            let locales = collect_scope_target_locales(
                &self.scope_locales,
                glossary.scope(),
                &glossary.source_locale,
                term.translations.keys().cloned(),
            );
            for loc in locales {
                let initial = term
                    .translations
                    .get(&loc)
                    .map(|r| r.translation.clone())
                    .unwrap_or_default();
                let placeholder = tf(
                    keys::GLOSSARY_EDIT_TRANSLATION_PLACEHOLDER,
                    &[("locale", loc.as_str().into())],
                );
                let input = cx.new(|cx| {
                    let mut state = InputState::new(window, cx).placeholder(placeholder);
                    state.set_value(initial, window, cx);
                    state
                });
                subscriptions.push(cx.subscribe_in(&input, window, Self::on_edit_input_enter));
                locale_inputs.push((loc, input));
            }
        }

        term_input.update(cx, |input, cx| input.focus(window, cx));
        self.editing = Some(TermInlineEditor {
            term_ix: ix,
            original_term: term.term,
            term_input,
            definition_input,
            notes_input,
            replacement_input,
            locale_inputs,
            case_sensitive: term.case_sensitive,
            exact_match: term.exact_match,
            _subscriptions: subscriptions,
        });
        self.status_message = None;
        self.list_state.remeasure_items(ix..ix + 1);
        self.list_state.scroll_to_reveal_item(ix);
        cx.notify();
    }

    fn cancel_inline_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.editing.take() {
            let prev_ix = prev.term_ix;
            if prev_ix < self.terms.len() {
                self.list_state.remeasure_items(prev_ix..prev_ix + 1);
            }
            cx.notify();
        }
    }

    fn on_edit_input_enter(
        &mut self,
        _state: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::PressEnter { .. }) {
            self.save_inline_edit(window, cx);
        }
    }

    fn on_inline_editor_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key.as_str() == "escape" {
            self.cancel_inline_edit(cx);
            cx.stop_propagation();
        }
    }

    fn save_inline_edit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(glossary) = self.glossary.clone() else {
            return;
        };
        let Some(editor) = self.editing.as_ref() else {
            return;
        };
        let new_term = editor.term_input.read(cx).value().trim().to_string();
        if new_term.is_empty() {
            return;
        }
        let definition = editor.definition_input.read(cx).value().trim().to_string();
        let notes = editor.notes_input.read(cx).value().trim().to_string();
        let replacement = editor.replacement_input.read(cx).value().trim().to_string();
        let original_term = editor.original_term.clone();
        let case_sensitive = editor.case_sensitive;
        let exact_match = editor.exact_match;
        let existing_pos = self
            .terms
            .get(editor.term_ix)
            .and_then(|t| t.part_of_speech.clone());

        let mut upsert = GlossaryTermUpsert {
            term: new_term.clone(),
            case_sensitive,
            exact_match,
            part_of_speech: existing_pos,
            definition: (!definition.is_empty()).then_some(definition),
            notes: (!notes.is_empty()).then_some(notes),
            replacement: (!replacement.is_empty()).then_some(replacement),
            ..GlossaryTermUpsert::default()
        };
        if glossary.kind == GlossaryKind::Terminology {
            for (loc, input) in &editor.locale_inputs {
                let val = input.read(cx).value().trim().to_string();
                upsert.translations.insert(loc.clone(), val);
            }
        } else if let Some(existing) = self.terms.get(editor.term_ix) {
            for (loc, tr) in &existing.translations {
                upsert
                    .translations
                    .insert(loc.clone(), tr.translation.clone());
            }
        }

        if let Ok(mut store) = TranslationStore::open_default() {
            if original_term != new_term {
                let _ = store.delete_glossary_terms(&glossary.id, &[original_term], None);
            }
            match store.upsert_glossary_terms(&glossary.id, &[upsert], None) {
                Ok(_) => {
                    self.editing = None;
                    self.reload(cx);
                    cx.emit(GlossaryViewEvent::GlossariesChanged);
                }
                Err(err) => {
                    self.status_message = Some(err.to_string());
                    cx.notify();
                }
            }
        }
    }

    fn sync_editing_locales_for_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(glossary) = self.glossary.clone() else {
            return;
        };
        if glossary.kind != GlossaryKind::Terminology {
            return;
        }
        let Some(editor) = self.editing.as_mut() else {
            return;
        };
        let existing_values: HashMap<String, String> = editor
            .locale_inputs
            .iter()
            .map(|(loc, inp)| (loc.clone(), inp.read(cx).value().to_string()))
            .collect();
        let non_empty_existing: Vec<String> = existing_values
            .iter()
            .filter(|(_, v)| !v.trim().is_empty())
            .map(|(k, _)| k.clone())
            .collect();
        let target_locales = collect_scope_target_locales(
            &self.scope_locales,
            glossary.scope(),
            &glossary.source_locale,
            non_empty_existing,
        );
        let mut new_locale_inputs = Vec::with_capacity(target_locales.len());
        let mut new_subs = vec![
            cx.subscribe_in(&editor.term_input, window, Self::on_edit_input_enter),
            cx.subscribe_in(&editor.definition_input, window, Self::on_edit_input_enter),
            cx.subscribe_in(&editor.notes_input, window, Self::on_edit_input_enter),
            cx.subscribe_in(&editor.replacement_input, window, Self::on_edit_input_enter),
        ];
        for loc in target_locales {
            let val = existing_values.get(&loc).cloned().unwrap_or_default();
            let placeholder = tf(
                keys::GLOSSARY_EDIT_TRANSLATION_PLACEHOLDER,
                &[("locale", loc.as_str().into())],
            );
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                state.set_value(val, window, cx);
                state
            });
            new_subs.push(cx.subscribe_in(&input, window, Self::on_edit_input_enter));
            new_locale_inputs.push((loc, input));
        }
        let ix = editor.term_ix;
        editor.locale_inputs = new_locale_inputs;
        editor._subscriptions = new_subs;
        if ix < self.terms.len() {
            self.list_state.remeasure_items(ix..ix + 1);
        }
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
            if let Err(err) = store.upsert_glossary_terms(&glossary.id, &[upsert], None) {
                self.status_message = Some(err.to_string());
            } else {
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
            let _ = store.delete_glossary_terms(&glossary.id, &[term_text], None);
            self.terms = store
                .list_glossary_terms(
                    &glossary.id,
                    (!self.filter_query.trim().is_empty()).then_some(self.filter_query.as_str()),
                )
                .unwrap_or_default();
            self.sync_list_preserving_scroll(prev_len, prev_scroll, removed_ix);
            cx.notify();
            cx.emit(GlossaryViewEvent::GlossariesChanged);
        }
    }

    fn confirm_delete_current_glossary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(glossary) = self.glossary.as_ref() else {
            return;
        };
        let body = tf(
            keys::DIALOG_DELETE_GLOSSARY_BODY,
            &[("name", glossary.name.as_str().into())],
        );
        let view_entity = cx.entity().clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view_delete = view_entity.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_GLOSSARY_TITLE))
                .w(px(440.))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(body.clone()),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(with_tooltip(
                            "delete-glossary-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-glossary-cancel-btn")
                                .accessibility_id("dialog.delete-glossary.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-glossary-confirm-tip",
                            t(keys::GLOSSARY_DELETE_BTN),
                            Button::new("delete-glossary-confirm-btn")
                                .accessibility_id("dialog.delete-glossary.confirm")
                                .accessibility_label(t(keys::GLOSSARY_DELETE_BTN))
                                .small()
                                .danger()
                                .label(t(keys::GLOSSARY_DELETE_BTN))
                                .on_click(move |_, window, cx| {
                                    view_delete.update(cx, |this, cx| {
                                        this.delete_current_glossary(cx);
                                    });
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }

    fn change_scope(&mut self, scope: GlossaryScope, window: &mut Window, cx: &mut Context<Self>) {
        let Some(glossary) = self.glossary.as_ref() else {
            return;
        };
        if glossary.scope() == scope {
            return;
        }
        let Ok(mut store) = TranslationStore::open_default() else {
            return;
        };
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
        match store.set_glossary_scope(&glossary.id, scope, project_id, ws_root) {
            Ok(updated) => {
                self.glossary = Some(updated);
                self.status_message = None;
                self.sync_editing_locales_for_scope(window, cx);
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

    fn delete_current_glossary(&mut self, cx: &mut Context<Self>) {
        let Some(glossary) = self.glossary.take() else {
            return;
        };
        if let Ok(store) = TranslationStore::open_default() {
            let _ = store.delete_glossary(&glossary.id);
        }
        self.terms.clear();
        self.editing = None;
        self.list_state.reset(0);
        cx.emit(GlossaryViewEvent::Deleted {
            glossary_id: glossary.id,
        });
        cx.notify();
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
        if let Some(editor) = self.editing.as_ref().filter(|e| e.term_ix == ix) {
            return self.render_inline_term_editor(ix, kind, editor, cx);
        }
        let Some(term) = self.terms.get(ix) else {
            return div().into_any_element();
        };
        self.render_term_row(ix, kind, term, cx)
    }

    fn render_inline_term_editor(
        &self,
        ix: usize,
        kind: GlossaryKind,
        editor: &TermInlineEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let case_sensitive = editor.case_sensitive;
        let exact_match = editor.exact_match;

        v_flex()
            .id(("glossary-term-editor", ix))
            .accessibility_id(format!("glossary.term.{ix}.editor"))
            .w_full()
            .gap_2p5()
            .px_4()
            .py_3()
            .bg(cx.theme().secondary.opacity(0.28))
            .border_b_1()
            .border_color(cx.theme().primary.opacity(0.45))
            .on_key_down(cx.listener(Self::on_inline_editor_key_down))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div().w(px(200.)).child(
                            Input::new(&editor.term_input)
                                .accessibility_id(format!("glossary.term.{ix}.edit.term"))
                                .aria_label(t(keys::GLOSSARY_COL_TERM))
                                .xsmall()
                                .w_full(),
                        ),
                    )
                    .when(kind == GlossaryKind::Forbidden, |row| {
                        row.child(
                            div().w(px(180.)).child(
                                Input::new(&editor.replacement_input)
                                    .accessibility_id(format!(
                                        "glossary.term.{ix}.edit.replacement"
                                    ))
                                    .aria_label(t(keys::GLOSSARY_COL_REPLACEMENT))
                                    .xsmall()
                                    .w_full(),
                            ),
                        )
                    })
                    .child(
                        div().flex_1().child(
                            Input::new(&editor.definition_input)
                                .accessibility_id(format!("glossary.term.{ix}.edit.definition"))
                                .aria_label(t(keys::GLOSSARY_COL_DETAILS))
                                .xsmall()
                                .w_full(),
                        ),
                    ),
            )
            .when(kind == GlossaryKind::Terminology, |col| {
                col.child(self.render_terminology_locale_inputs(ix, editor, cx))
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_3()
                    .child(
                        div().flex_1().child(
                            Input::new(&editor.notes_input)
                                .accessibility_id(format!("glossary.term.{ix}.edit.notes"))
                                .aria_label(t(keys::GLOSSARY_EDIT_NOTES_PLACEHOLDER))
                                .xsmall()
                                .w_full(),
                        ),
                    )
                    .child(
                        h_flex()
                            .id(("glossary-edit-case-wrap", ix))
                            .accessibility_id(format!("glossary.term.{ix}.edit.case-sensitive"))
                            .items_center()
                            .gap_1p5()
                            .child(
                                Switch::new(("glossary-edit-case", ix))
                                    .accessibility_label(t(keys::GLOSSARY_EDIT_CASE_SENSITIVE))
                                    .xsmall()
                                    .checked(case_sensitive)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        if let Some(ed) = this.editing.as_mut() {
                                            ed.case_sensitive = *checked;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::GLOSSARY_EDIT_CASE_SENSITIVE)),
                            ),
                    )
                    .child(
                        h_flex()
                            .id(("glossary-edit-exact-wrap", ix))
                            .accessibility_id(format!("glossary.term.{ix}.edit.exact-match"))
                            .items_center()
                            .gap_1p5()
                            .child(
                                Switch::new(("glossary-edit-exact", ix))
                                    .accessibility_label(t(keys::GLOSSARY_EDIT_EXACT_MATCH))
                                    .xsmall()
                                    .checked(exact_match)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        if let Some(ed) = this.editing.as_mut() {
                                            ed.exact_match = *checked;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::GLOSSARY_EDIT_EXACT_MATCH)),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Button::new(("glossary-edit-cancel", ix))
                                    .accessibility_id(format!("glossary.term.{ix}.edit.cancel"))
                                    .accessibility_label(t(keys::GLOSSARY_EDIT_CANCEL_BTN))
                                    .outline()
                                    .xsmall()
                                    .label(t(keys::GLOSSARY_EDIT_CANCEL_BTN))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_inline_edit(cx);
                                    })),
                            )
                            .child(
                                Button::new(("glossary-edit-save", ix))
                                    .accessibility_id(format!("glossary.term.{ix}.edit.save"))
                                    .accessibility_label(t(keys::GLOSSARY_EDIT_SAVE_BTN))
                                    .primary()
                                    .xsmall()
                                    .label(t(keys::GLOSSARY_EDIT_SAVE_BTN))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_inline_edit(window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_terminology_locale_inputs(
        &self,
        ix: usize,
        editor: &TermInlineEditor,
        cx: &Context<Self>,
    ) -> AnyElement {
        if editor.locale_inputs.is_empty() {
            return div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::GLOSSARY_EDIT_NO_TARGET_LOCALES))
                .into_any_element();
        }

        v_flex()
            .w_full()
            .gap_1p5()
            .pl_2()
            .border_l_2()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::GLOSSARY_EDIT_TRANSLATIONS_LABEL)),
            )
            .children(editor.locale_inputs.iter().map(|(loc, input)| {
                let aria = tf(
                    keys::GLOSSARY_EDIT_TRANSLATION_PLACEHOLDER,
                    &[("locale", loc.as_str().into())],
                );
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(76.))
                            .flex_shrink_0()
                            .text_xs()
                            .font_semibold()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(loc.clone()),
                    )
                    .child(
                        div().flex_1().child(
                            Input::new(input)
                                .accessibility_id(format!("glossary.term.{ix}.edit.locale.{loc}"))
                                .aria_label(aria)
                                .xsmall()
                                .w_full(),
                        ),
                    )
            }))
            .into_any_element()
    }

    fn render_term_row(
        &self,
        ix: usize,
        kind: GlossaryKind,
        term: &GlossaryTermRecord,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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

        let is_highlighted = self.highlighted_term_id.as_deref() == Some(term.id.as_str());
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
            .when(is_highlighted, |row| row.bg(cx.theme().list_active))
            .hover(|s| s.bg(cx.theme().list_hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.start_editing_term(ix, window, cx);
            }))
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
            .child(with_tooltip(
                SharedString::from(format!("glossary-edit-term-tip-{ix}")),
                t(keys::TOOLTIP_GLOSSARY_EDIT_TERM),
                Button::new(("glossary-edit-term-btn", ix))
                    .accessibility_id(format!("glossary.term.{ix}.edit"))
                    .accessibility_label(t(keys::GLOSSARY_CTX_EDIT_TERM))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Pencil)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_editing_term(ix, window, cx);
                    })),
            ))
            .context_menu(move |menu, _window, _cx| {
                let view_edit = view_entity.clone();
                let view_del = view_entity.clone();
                let term_text = term_for_del.clone();
                menu.item(
                    PopupMenuItem::new(t(keys::GLOSSARY_CTX_EDIT_TERM))
                        .icon(IconName::Pencil)
                        .on_click(move |_, window, cx| {
                            view_edit.update(cx, |this, cx| {
                                this.start_editing_term(ix, window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(t(keys::GLOSSARY_CTX_DELETE_TERM))
                        .icon(IconName::Trash)
                        .danger()
                        .on_click(move |_, _window, cx| {
                            view_del.update(cx, |this, cx| {
                                this.delete_term(term_text.clone(), cx);
                            });
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for GlossaryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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

        let export_id = glossary.id.clone();
        let export_name = glossary.name.clone();
        let kind = glossary.kind;
        let active_scope = glossary.scope();

        v_flex()
            .track_focus(&self.focus_handle)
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
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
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
                                    .items_center()
                                    .gap_1p5()
                                    .child(with_tooltip(
                                        "glossary-import-tip",
                                        t(keys::GLOSSARY_IMPORT_BTN),
                                        Button::new("glossary-import-btn")
                                            .accessibility_id("glossary.import")
                                            .accessibility_label(t(keys::GLOSSARY_IMPORT_BTN))
                                            .xsmall()
                                            .label(t(keys::GLOSSARY_IMPORT_BTN))
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(GlossaryViewEvent::RequestImportGlossary);
                                            })),
                                    ))
                                    .child(with_tooltip(
                                        "glossary-export-tip",
                                        t(keys::GLOSSARY_EXPORT_BTN),
                                        Button::new("glossary-export-btn")
                                            .accessibility_id("glossary.export")
                                            .accessibility_label(t(keys::GLOSSARY_EXPORT_BTN))
                                            .xsmall()
                                            .label(t(keys::GLOSSARY_EXPORT_BTN))
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(GlossaryViewEvent::RequestExportGlossary {
                                                    glossary_id: export_id.clone(),
                                                    name: export_name.clone(),
                                                });
                                            })),
                                    ))
                                    .child(with_tooltip(
                                        "glossary-delete-tip",
                                        t(keys::GLOSSARY_DELETE_BTN),
                                        Button::new("glossary-delete-btn")
                                            .accessibility_id("glossary.delete")
                                            .accessibility_label(t(keys::GLOSSARY_DELETE_BTN))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Trash)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.confirm_delete_current_glossary(window, cx);
                                            })),
                                    )),
                            ),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_scope_target_locales_respects_scope_dedups_and_excludes_source() {
        let scopes = GlossaryScopeLocales {
            project: vec!["en".into(), "fr".into()],
            workspace: vec!["en".into(), "fr".into(), "de".into(), "FR".into()],
            global: vec!["en".into(), "fr".into(), "de".into(), "ja".into()],
        };

        assert_eq!(
            collect_scope_target_locales(&scopes, GlossaryScope::Project, "en", []),
            vec!["fr".to_string()]
        );
        assert_eq!(
            collect_scope_target_locales(&scopes, GlossaryScope::Workspace, "en", []),
            vec!["de".to_string(), "fr".to_string()]
        );
        assert_eq!(
            collect_scope_target_locales(
                &scopes,
                GlossaryScope::Global,
                "EN",
                vec!["es".to_string(), "ja".to_string()]
            ),
            vec![
                "de".to_string(),
                "es".to_string(),
                "fr".to_string(),
                "ja".to_string()
            ]
        );
    }
}
