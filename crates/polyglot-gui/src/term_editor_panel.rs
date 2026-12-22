//! Docked split panel for editing a single CAT glossary term alongside [`crate::glossary_view::GlossaryView`].

use crate::glossary_view::{GlossaryScopeLocales, collect_scope_target_locales};
use crate::i18n::{keys, t, tf};
use crate::with_tooltip;
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListState,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, list, px,
};
use polyglot_lib::{GlossaryKind, GlossaryRecord, GlossaryTermRecord, GlossaryTermUpsert};
use std::collections::{BTreeMap, HashMap};

const LIST_OVERDRAW_PX: f32 = 300.0;

/// Events emitted by [`TermEditorPanel`] to [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEditorPanelEvent {
    /// Emitted when the user requests closing the Term editor panel.
    Closed,
    /// Emitted when the user saves changes to the currently loaded term.
    SaveTerm {
        /// Identifier of the glossary owning this term.
        glossary_id: String,
        /// Original term text before editing (used to delete old entry on rename).
        original_term: String,
        /// Updated term payload to upsert.
        upsert: GlossaryTermUpsert,
    },
    /// Emitted when the user clicks Previous (carrying any valid unsaved edit to auto-save).
    PreviousTerm {
        /// Identifier of the glossary owning this term.
        glossary_id: String,
        /// Identifier of the term currently loaded in the editor.
        current_term_id: String,
        /// Optional `(original_term, upsert)` to persist before moving to the previous term.
        pending_save: Option<(String, GlossaryTermUpsert)>,
    },
    /// Emitted when the user clicks Next (carrying any valid unsaved edit to auto-save).
    NextTerm {
        /// Identifier of the glossary owning this term.
        glossary_id: String,
        /// Identifier of the term currently loaded in the editor.
        current_term_id: String,
        /// Optional `(original_term, upsert)` to persist before moving to the next term.
        pending_save: Option<(String, GlossaryTermUpsert)>,
    },
}

/// Docked right-hand split panel for editing a single glossary term's fields, flags and
/// (for Terminology glossaries) per-locale target translations.
pub struct TermEditorPanel {
    focus_handle: FocusHandle,
    glossary: Option<GlossaryRecord>,
    term_id: Option<String>,
    original_term: String,
    existing_part_of_speech: Option<String>,
    existing_translations: BTreeMap<String, String>,
    term_input: Entity<InputState>,
    definition_input: Entity<InputState>,
    notes_input: Entity<InputState>,
    replacement_input: Entity<InputState>,
    locale_inputs: Vec<(String, Entity<InputState>)>,
    locale_list_state: ListState,
    case_sensitive: bool,
    exact_match: bool,
    initial_term: String,
    initial_definition: String,
    initial_notes: String,
    initial_replacement: String,
    initial_case_sensitive: bool,
    initial_exact_match: bool,
    initial_locale_values: BTreeMap<String, String>,
    has_prev: bool,
    has_next: bool,
    status_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for TermEditorPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<TermEditorPanelEvent> for TermEditorPanel {}

impl TermEditorPanel {
    /// Creates an empty [`TermEditorPanel`] ready to load glossary terms.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let term_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(t(keys::GLOSSARY_TERM_PLACEHOLDER)));
        let definition_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(keys::GLOSSARY_DEF_PLACEHOLDER)));
        let notes_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::GLOSSARY_EDIT_NOTES_PLACEHOLDER))
        });
        let replacement_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::GLOSSARY_REPLACEMENT_PLACEHOLDER))
        });

        let subscriptions = vec![
            cx.subscribe_in(&term_input, window, Self::on_input_event),
            cx.subscribe_in(&definition_input, window, Self::on_input_event),
            cx.subscribe_in(&notes_input, window, Self::on_input_event),
            cx.subscribe_in(&replacement_input, window, Self::on_input_event),
        ];

        Self {
            focus_handle,
            glossary: None,
            term_id: None,
            original_term: String::new(),
            existing_part_of_speech: None,
            existing_translations: BTreeMap::new(),
            term_input,
            definition_input,
            notes_input,
            replacement_input,
            locale_inputs: Vec::new(),
            locale_list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            case_sensitive: false,
            exact_match: false,
            initial_term: String::new(),
            initial_definition: String::new(),
            initial_notes: String::new(),
            initial_replacement: String::new(),
            initial_case_sensitive: false,
            initial_exact_match: false,
            initial_locale_values: BTreeMap::new(),
            has_prev: false,
            has_next: false,
            status_error: None,
            _subscriptions: subscriptions,
        }
    }

    /// Loads `term` from `glossary` into the editor inputs and focuses the term field.
    #[allow(clippy::too_many_arguments)]
    pub fn load_term(
        &mut self,
        glossary: GlossaryRecord,
        term: GlossaryTermRecord,
        scope_locales: &GlossaryScopeLocales,
        has_prev: bool,
        has_next: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let def_val = term.definition.clone().unwrap_or_default();
        let notes_val = term.notes.clone().unwrap_or_default();
        let repl_val = term.replacement.clone().unwrap_or_default();

        self.term_input
            .update(cx, |i, cx| i.set_value(term.term.clone(), window, cx));
        self.definition_input
            .update(cx, |i, cx| i.set_value(def_val.clone(), window, cx));
        self.notes_input
            .update(cx, |i, cx| i.set_value(notes_val.clone(), window, cx));
        self.replacement_input
            .update(cx, |i, cx| i.set_value(repl_val.clone(), window, cx));

        let mut subscriptions = vec![
            cx.subscribe_in(&self.term_input, window, Self::on_input_event),
            cx.subscribe_in(&self.definition_input, window, Self::on_input_event),
            cx.subscribe_in(&self.notes_input, window, Self::on_input_event),
            cx.subscribe_in(&self.replacement_input, window, Self::on_input_event),
        ];

        let mut locale_inputs = Vec::new();
        let mut initial_locale_values = BTreeMap::new();
        if glossary.kind == GlossaryKind::Terminology {
            let locales = collect_scope_target_locales(
                scope_locales,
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
                    state.set_value(initial.clone(), window, cx);
                    state
                });
                subscriptions.push(cx.subscribe_in(&input, window, Self::on_input_event));
                initial_locale_values.insert(loc.clone(), initial.trim().to_string());
                locale_inputs.push((loc, input));
            }
        }

        self.existing_translations = term
            .translations
            .iter()
            .map(|(loc, tr)| (loc.clone(), tr.translation.clone()))
            .collect();
        self.existing_part_of_speech = term.part_of_speech.clone();
        self.original_term = term.term.clone();
        self.term_id = Some(term.id);
        self.glossary = Some(glossary);
        self.case_sensitive = term.case_sensitive;
        self.exact_match = term.exact_match;
        self.initial_term = term.term.trim().to_string();
        self.initial_definition = def_val.trim().to_string();
        self.initial_notes = notes_val.trim().to_string();
        self.initial_replacement = repl_val.trim().to_string();
        self.initial_case_sensitive = term.case_sensitive;
        self.initial_exact_match = term.exact_match;
        self.initial_locale_values = initial_locale_values;
        self.locale_list_state.reset(locale_inputs.len());
        self.locale_inputs = locale_inputs;
        self.has_prev = has_prev;
        self.has_next = has_next;
        self.status_error = None;
        self._subscriptions = subscriptions;

        self.term_input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    /// Updates Previous/Next button availability without resetting editor inputs.
    pub fn set_neighbors(&mut self, has_prev: bool, has_next: bool, cx: &mut Context<Self>) {
        if self.has_prev != has_prev || self.has_next != has_next {
            self.has_prev = has_prev;
            self.has_next = has_next;
            cx.notify();
        }
    }

    /// Sets or clears an inline error banner (for example if saving failed).
    pub fn set_status_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.status_error = error;
        cx.notify();
    }

    /// Re-synchronizes Terminology target locale inputs after the glossary scope changes,
    /// preserving any values already typed by the user.
    pub fn sync_locales_for_scope(
        &mut self,
        glossary: GlossaryRecord,
        scope_locales: &GlossaryScopeLocales,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.glossary.as_ref().map(|g| g.id.as_str()) != Some(glossary.id.as_str()) {
            return;
        }
        self.glossary = Some(glossary.clone());
        if glossary.kind != GlossaryKind::Terminology {
            cx.notify();
            return;
        }

        let existing_values: HashMap<String, String> = self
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
            scope_locales,
            glossary.scope(),
            &glossary.source_locale,
            non_empty_existing,
        );

        let mut new_locale_inputs = Vec::with_capacity(target_locales.len());
        let mut new_subs = vec![
            cx.subscribe_in(&self.term_input, window, Self::on_input_event),
            cx.subscribe_in(&self.definition_input, window, Self::on_input_event),
            cx.subscribe_in(&self.notes_input, window, Self::on_input_event),
            cx.subscribe_in(&self.replacement_input, window, Self::on_input_event),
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
            new_subs.push(cx.subscribe_in(&input, window, Self::on_input_event));
            new_locale_inputs.push((loc, input));
        }

        self.locale_list_state.reset(new_locale_inputs.len());
        self.locale_inputs = new_locale_inputs;
        self._subscriptions = new_subs;
        cx.notify();
    }

    /// Clears the loaded term state when the panel closes.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.glossary = None;
        self.term_id = None;
        self.original_term.clear();
        self.locale_inputs.clear();
        self.locale_list_state.reset(0);
        self.has_prev = false;
        self.has_next = false;
        self.status_error = None;
        cx.notify();
    }

    /// Returns the loaded glossary identifier, if any.
    pub fn glossary_id(&self) -> Option<&str> {
        self.glossary.as_ref().map(|g| g.id.as_str())
    }

    /// Returns the loaded term identifier, if any.
    pub fn current_term_id(&self) -> Option<&str> {
        self.term_id.as_deref()
    }

    /// Returns the original term text currently loaded in the panel, if any.
    pub fn current_term_name(&self) -> Option<&str> {
        self.term_id.as_ref().map(|_| self.original_term.as_str())
    }

    /// Returns `true` if any field or switch differs from the loaded term snapshot.
    pub fn has_unsaved_changes(&self, cx: &App) -> bool {
        if self.term_id.is_none() {
            return false;
        }
        if self.term_input.read(cx).value().trim() != self.initial_term
            || self.definition_input.read(cx).value().trim() != self.initial_definition
            || self.notes_input.read(cx).value().trim() != self.initial_notes
            || self.replacement_input.read(cx).value().trim() != self.initial_replacement
            || self.case_sensitive != self.initial_case_sensitive
            || self.exact_match != self.initial_exact_match
        {
            return true;
        }
        for (loc, input) in &self.locale_inputs {
            let current = input.read(cx).value().trim().to_string();
            let initial = self
                .initial_locale_values
                .get(loc)
                .map(String::as_str)
                .unwrap_or("");
            if current != initial {
                return true;
            }
        }
        false
    }

    /// Returns `true` if the current term text is non-empty and ready to save.
    pub fn can_save(&self, cx: &App) -> bool {
        self.term_id.is_some() && !self.term_input.read(cx).value().trim().is_empty()
    }

    /// Builds `(glossary_id, original_term, GlossaryTermUpsert)` from the current inputs.
    pub fn build_upsert(&self, cx: &App) -> Option<(String, String, GlossaryTermUpsert)> {
        let glossary = self.glossary.as_ref()?;
        let new_term = self.term_input.read(cx).value().trim().to_string();
        if new_term.is_empty() {
            return None;
        }
        let definition = self.definition_input.read(cx).value().trim().to_string();
        let notes = self.notes_input.read(cx).value().trim().to_string();
        let replacement = self.replacement_input.read(cx).value().trim().to_string();

        let mut upsert = GlossaryTermUpsert {
            term: new_term,
            case_sensitive: self.case_sensitive,
            exact_match: self.exact_match,
            part_of_speech: self.existing_part_of_speech.clone(),
            definition: (!definition.is_empty()).then_some(definition),
            notes: (!notes.is_empty()).then_some(notes),
            replacement: (!replacement.is_empty()).then_some(replacement),
            ..GlossaryTermUpsert::default()
        };

        if glossary.kind == GlossaryKind::Terminology {
            for (loc, input) in &self.locale_inputs {
                let val = input.read(cx).value().trim().to_string();
                upsert.translations.insert(loc.clone(), val);
            }
        } else {
            for (loc, val) in &self.existing_translations {
                upsert.translations.insert(loc.clone(), val.clone());
            }
        }

        Some((glossary.id.clone(), self.original_term.clone(), upsert))
    }

    /// Emits [`TermEditorPanelEvent::SaveTerm`] if the current term is valid.
    pub fn trigger_save(&mut self, cx: &mut Context<Self>) {
        if let Some((glossary_id, original_term, upsert)) = self.build_upsert(cx) {
            cx.emit(TermEditorPanelEvent::SaveTerm {
                glossary_id,
                original_term,
                upsert,
            });
        }
    }

    /// Emits [`TermEditorPanelEvent::PreviousTerm`] if a previous term exists.
    pub fn trigger_prev(&mut self, cx: &mut Context<Self>) {
        if !self.has_prev {
            return;
        }
        let Some(glossary_id) = self.glossary.as_ref().map(|g| g.id.clone()) else {
            return;
        };
        let Some(current_term_id) = self.term_id.clone() else {
            return;
        };
        let pending_save = if self.has_unsaved_changes(cx) {
            self.build_upsert(cx).map(|(_, orig, up)| (orig, up))
        } else {
            None
        };
        cx.emit(TermEditorPanelEvent::PreviousTerm {
            glossary_id,
            current_term_id,
            pending_save,
        });
    }

    /// Emits [`TermEditorPanelEvent::NextTerm`] if a next term exists.
    pub fn trigger_next(&mut self, cx: &mut Context<Self>) {
        if !self.has_next {
            return;
        }
        let Some(glossary_id) = self.glossary.as_ref().map(|g| g.id.clone()) else {
            return;
        };
        let Some(current_term_id) = self.term_id.clone() else {
            return;
        };
        let pending_save = if self.has_unsaved_changes(cx) {
            self.build_upsert(cx).map(|(_, orig, up)| (orig, up))
        } else {
            None
        };
        cx.emit(TermEditorPanelEvent::NextTerm {
            glossary_id,
            current_term_id,
            pending_save,
        });
    }

    /// Returns the term text input handle (useful in UI tests).
    #[doc(hidden)]
    pub fn term_input(&self) -> Entity<InputState> {
        self.term_input.clone()
    }

    /// Returns the definition input handle (useful in UI tests).
    #[doc(hidden)]
    pub fn definition_input(&self) -> Entity<InputState> {
        self.definition_input.clone()
    }

    /// Returns the notes input handle (useful in UI tests).
    #[doc(hidden)]
    pub fn notes_input(&self) -> Entity<InputState> {
        self.notes_input.clone()
    }

    /// Returns the replacement input handle (useful in UI tests).
    #[doc(hidden)]
    pub fn replacement_input(&self) -> Entity<InputState> {
        self.replacement_input.clone()
    }

    /// Returns the per-locale translation input handles for Terminology glossaries.
    #[doc(hidden)]
    pub fn locale_inputs(&self) -> &[(String, Entity<InputState>)] {
        &self.locale_inputs
    }

    fn on_input_event(
        &mut self,
        _state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.status_error = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                self.trigger_save(cx);
            }
            _ => {}
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if key == "escape" {
            cx.emit(TermEditorPanelEvent::Closed);
            cx.stop_propagation();
            return;
        }
        if key == "enter" && (mods.platform || mods.control) {
            self.trigger_save(cx);
            cx.stop_propagation();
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

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let dirty = self.has_unsaved_changes(cx);
        let save_enabled = dirty && self.can_save(cx);
        let kind = self.glossary.as_ref().map(|g| g.kind);

        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .px_4()
            .py_2p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.25))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::TERM_EDITOR_TITLE)),
                    )
                    .when_some(kind, |row, k| row.child(Self::render_kind_tag(k))),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .child(with_tooltip(
                        "term-editor-prev-tip",
                        t(keys::TOOLTIP_TERM_EDITOR_PREV),
                        Button::new("term-editor-prev-btn")
                            .accessibility_id("term-editor-panel.prev")
                            .accessibility_label(t(keys::PREVIEW_PREV_MESSAGE_BTN))
                            .outline()
                            .xsmall()
                            .label(t(keys::PREVIEW_PREV_MESSAGE_BTN))
                            .disabled(!self.has_prev)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_prev(cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "term-editor-next-tip",
                        t(keys::TOOLTIP_TERM_EDITOR_NEXT),
                        Button::new("term-editor-next-btn")
                            .accessibility_id("term-editor-panel.next")
                            .accessibility_label(t(keys::PREVIEW_NEXT_MESSAGE_BTN))
                            .outline()
                            .xsmall()
                            .label(t(keys::PREVIEW_NEXT_MESSAGE_BTN))
                            .disabled(!self.has_next)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_next(cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "term-editor-save-tip",
                        t(keys::TOOLTIP_TERM_EDITOR_SAVE),
                        Button::new("term-editor-save-btn")
                            .accessibility_id("term-editor-panel.save")
                            .accessibility_label(t(keys::GLOSSARY_EDIT_SAVE_BTN))
                            .primary()
                            .xsmall()
                            .label(t(keys::GLOSSARY_EDIT_SAVE_BTN))
                            .disabled(!save_enabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_save(cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "term-editor-close-tip",
                        t(keys::TOOLTIP_TERM_EDITOR_CLOSE),
                        Button::new("term-editor-close-btn")
                            .accessibility_id("term-editor-panel.close")
                            .accessibility_label(t(keys::TOOLTIP_TERM_EDITOR_CLOSE))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(TermEditorPanelEvent::Closed);
                            })),
                    )),
            )
            .into_any_element()
    }

    fn render_locale_row(&self, ix: usize, cx: &App) -> AnyElement {
        let Some((loc, input)) = self.locale_inputs.get(ix) else {
            return div().into_any_element();
        };
        let aria = tf(
            keys::GLOSSARY_EDIT_TRANSLATION_PLACEHOLDER,
            &[("locale", loc.as_str().into())],
        );
        h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_4()
            .py_1()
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
                div().flex_1().min_w_0().child(
                    Input::new(input)
                        .accessibility_id(format!("term-editor-panel.locale.{loc}"))
                        .aria_label(aria)
                        .small()
                        .w_full(),
                ),
            )
            .into_any_element()
    }

    fn render_terminology_section(&self, cx: &Context<Self>) -> AnyElement {
        if self.locale_inputs.is_empty() {
            return div()
                .px_4()
                .py_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::GLOSSARY_EDIT_NO_TARGET_LOCALES))
                .into_any_element();
        }

        let view = cx.entity().clone();
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .px_4()
                    .pt_3()
                    .pb_1p5()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::GLOSSARY_EDIT_TRANSLATIONS_LABEL)),
            )
            .child(
                div()
                    .id("term-editor-locale-list")
                    .test_support()
                    .accessibility_id("term-editor-panel.locales")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        list(self.locale_list_state.clone(), move |ix, _window, cx| {
                            view.read(cx).render_locale_row(ix, cx)
                        })
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.locale_list_state),
            )
            .into_any_element()
    }
}

impl Render for TermEditorPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.glossary.as_ref().map(|g| g.kind);
        let case_sensitive = self.case_sensitive;
        let exact_match = self.exact_match;

        v_flex()
            .id("term-editor-panel")
            .test_support()
            .accessibility_id("term-editor-panel.panel")
            .size_full()
            .overflow_hidden()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_key_down))
            .child(self.render_header(cx))
            .when_some(self.status_error.clone(), |col, err| {
                col.child(
                    div()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(cx.theme().danger.opacity(0.4))
                        .bg(cx.theme().danger.opacity(0.1))
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(SharedString::from(err)),
                )
            })
            .child(
                v_flex()
                    .w_full()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .child(
                        v_flex()
                            .w_full()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::GLOSSARY_COL_TERM)),
                            )
                            .child(
                                Input::new(&self.term_input)
                                    .accessibility_id("term-editor-panel.term")
                                    .aria_label(t(keys::GLOSSARY_COL_TERM))
                                    .small()
                                    .w_full(),
                            ),
                    )
                    .when(kind == Some(GlossaryKind::Forbidden), |col| {
                        col.child(
                            v_flex()
                                .w_full()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(t(keys::GLOSSARY_COL_REPLACEMENT)),
                                )
                                .child(
                                    Input::new(&self.replacement_input)
                                        .accessibility_id("term-editor-panel.replacement")
                                        .aria_label(t(keys::GLOSSARY_COL_REPLACEMENT))
                                        .small()
                                        .w_full(),
                                ),
                        )
                    })
                    .child(
                        v_flex()
                            .w_full()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::GLOSSARY_COL_DETAILS)),
                            )
                            .child(
                                Input::new(&self.definition_input)
                                    .accessibility_id("term-editor-panel.definition")
                                    .aria_label(t(keys::GLOSSARY_COL_DETAILS))
                                    .small()
                                    .w_full(),
                            ),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::GLOSSARY_EDIT_NOTES_PLACEHOLDER)),
                            )
                            .child(
                                Input::new(&self.notes_input)
                                    .accessibility_id("term-editor-panel.notes")
                                    .aria_label(t(keys::GLOSSARY_EDIT_NOTES_PLACEHOLDER))
                                    .small()
                                    .w_full(),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_4()
                            .pt_1()
                            .child(
                                h_flex()
                                    .id("term-editor-case-wrap")
                                    .accessibility_id("term-editor-panel.case-sensitive")
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Switch::new("term-editor-case-switch")
                                            .accessibility_label(t(
                                                keys::GLOSSARY_EDIT_CASE_SENSITIVE,
                                            ))
                                            .xsmall()
                                            .checked(case_sensitive)
                                            .on_click(cx.listener(
                                                |this, checked: &bool, _, cx| {
                                                    this.case_sensitive = *checked;
                                                    cx.notify();
                                                },
                                            )),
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
                                    .id("term-editor-exact-wrap")
                                    .accessibility_id("term-editor-panel.exact-match")
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Switch::new("term-editor-exact-switch")
                                            .accessibility_label(t(keys::GLOSSARY_EDIT_EXACT_MATCH))
                                            .xsmall()
                                            .checked(exact_match)
                                            .on_click(cx.listener(
                                                |this, checked: &bool, _, cx| {
                                                    this.exact_match = *checked;
                                                    cx.notify();
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(t(keys::GLOSSARY_EDIT_EXACT_MATCH)),
                                    ),
                            ),
                    ),
            )
            .when(kind == Some(GlossaryKind::Terminology), |col| {
                col.child(self.render_terminology_section(cx))
            })
    }
}
