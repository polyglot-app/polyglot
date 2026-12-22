//! Modal dialog for live previewing a localization message and all of its translations
//! with interactive variable experimentation.

use crate::i18n::{keys, t, tf};
use crate::{text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListState,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, list, px,
};
use polyglot_lib::{
    MessagePreviewSnapshot, MessageVariableSpec, PreviewLocaleEntry, PreviewLocaleStatus,
    VariableKind, find_pattern_by_key, hash_pattern, parse_single_message_for_preview,
    render_message_key,
};
use std::collections::BTreeMap;
use std::time::Duration;

const SCHEMA_MAX_HEIGHT_PX: f32 = 220.0;
const LIST_OVERDRAW_PX: f32 = 300.0;
const INLINE_EDIT_DEBOUNCE_MS: u64 = 350;

/// Events emitted by [`MessagePreviewModal`] to [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessagePreviewModalEvent {
    /// Emitted when the preview panel is dismissed.
    Closed,
    /// Emitted after debounce (or on flush) when a locale's message value is edited inline.
    SaveLocaleEdit {
        /// Optional target project index when opened from a workspace summary.
        project_ix: Option<usize>,
        /// Message key (or `msg.attr` for Fluent attributes) being edited.
        key: String,
        /// BCP 47 locale tag being edited (source or target).
        locale: String,
        /// Value-only message text (without `key =` prefix or comments).
        raw_value: String,
    },
}

struct VariableField {
    spec: MessageVariableSpec,
    input: Entity<InputState>,
}

/// Docked editor split panel showing live-formatted previews of a message across all locales
/// with click-to-edit inline value editing and a collapsible variable schema form.
pub struct MessagePreviewModal {
    focus_handle: FocusHandle,
    project_ix: Option<usize>,
    snapshot: Option<MessagePreviewSnapshot>,
    schema_expanded: bool,
    values: BTreeMap<String, String>,
    var_fields: Vec<VariableField>,
    list_state: ListState,
    editing_locale: Option<String>,
    edit_input: Option<Entity<TextareaState>>,
    edit_sub: Option<Subscription>,
    edit_save_task: Option<Task<()>>,
    pending_edit: Option<(String, String)>,
    edit_parse_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MessagePreviewModalEvent> for MessagePreviewModal {}

impl Focusable for MessagePreviewModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MessagePreviewModal {
    /// Creates an empty [`MessagePreviewModal`] ready to be populated via [`Self::open`].
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            project_ix: None,
            snapshot: None,
            schema_expanded: false,
            values: BTreeMap::new(),
            var_fields: Vec::new(),
            list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            editing_locale: None,
            edit_input: None,
            edit_sub: None,
            edit_save_task: None,
            pending_edit: None,
            edit_parse_error: None,
            _subscriptions: Vec::new(),
        }
    }

    /// Loads `snapshot` into the panel (defaulting `project_ix` to `None`), resets the schema form
    /// to collapsed with sensible defaults and focuses the panel.
    pub fn open(
        &mut self,
        snapshot: MessagePreviewSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_for_project(None, snapshot, window, cx);
    }

    /// Loads `snapshot` for `project_ix` into the split panel, flushing any pending inline edit.
    pub fn open_for_project(
        &mut self,
        project_ix: Option<usize>,
        snapshot: MessagePreviewSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_edit(cx);
        self.editing_locale = None;
        self.edit_input = None;
        self.edit_sub = None;
        self.edit_parse_error = None;
        self.project_ix = project_ix;
        self.schema_expanded = false;
        self.values = snapshot.default_values();
        self.var_fields.clear();
        self._subscriptions.clear();

        for spec in &snapshot.variables {
            let var_name = spec.name.clone();
            let placeholder = tf(
                keys::PREVIEW_MODAL_VAR_PLACEHOLDER,
                &[("name", var_name.as_str().into())],
            );
            let default_val = spec.default_value.clone();
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                state.set_value(default_val, window, cx);
                state
            });
            let sub = cx.subscribe_in(
                &input,
                window,
                move |this, state, event: &InputEvent, _window, cx| {
                    this.on_var_input_change(&var_name, state, event, cx);
                },
            );
            self._subscriptions.push(sub);
            self.var_fields.push(VariableField {
                spec: spec.clone(),
                input,
            });
        }

        let locale_count = snapshot.locales.len();
        self.snapshot = Some(snapshot);
        self.list_state.reset(locale_count);
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Returns the locale tag currently in inline edit mode, if any.
    pub fn editing_locale(&self) -> Option<&str> {
        self.editing_locale.as_deref()
    }

    /// Switches `locale` into inline value-only edit mode.
    pub fn start_editing_locale(
        &mut self,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_locale.as_deref() == Some(locale) {
            return;
        }
        self.flush_pending_edit(cx);
        let prev_ix = self
            .editing_locale
            .as_deref()
            .and_then(|l| self.locale_index(l));
        let Some(entry_ix) = self.locale_index(locale) else {
            return;
        };
        let initial_value = self
            .snapshot
            .as_ref()
            .and_then(|s| s.locales.get(entry_ix))
            .and_then(|e| e.raw_value.clone())
            .unwrap_or_default();
        let placeholder = tf(keys::PREVIEW_EDIT_PLACEHOLDER, &[("locale", locale.into())]);
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).placeholder(placeholder);
            state.set_value(initial_value, window, cx);
            state
        });
        input.read(cx).focus_handle(cx).focus(window, cx);

        let loc_owned = locale.to_string();
        let sub = cx.subscribe_in(
            &input,
            window,
            move |this, state, event: &InputEvent, window, cx| {
                this.on_edit_input_change(&loc_owned, state, event, window, cx);
            },
        );
        self.editing_locale = Some(locale.to_string());
        self.edit_input = Some(input);
        self.edit_sub = Some(sub);
        self.edit_parse_error = None;
        if let Some(p) = prev_ix {
            self.list_state.remeasure_items(p..p + 1);
        }
        self.list_state.remeasure_items(entry_ix..entry_ix + 1);
        cx.notify();
    }

    /// Commits any pending inline edit and returns the active row to preview mode.
    pub fn finish_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(locale), Some(input)) = (self.editing_locale.clone(), self.edit_input.as_ref())
        {
            let current = input.read(cx).value().to_string();
            let stored = self
                .snapshot
                .as_ref()
                .and_then(|s| s.locales.iter().find(|e| e.locale == locale))
                .and_then(|e| e.raw_value.as_deref())
                .unwrap_or("");
            if current != stored {
                self.apply_inline_edit_value(&locale, current, window, cx);
            }
        }
        self.flush_pending_edit(cx);
        let prev_ix = self
            .editing_locale
            .as_deref()
            .and_then(|l| self.locale_index(l));
        self.editing_locale = None;
        self.edit_input = None;
        self.edit_sub = None;
        self.edit_parse_error = None;
        if let Some(p) = prev_ix {
            self.list_state.remeasure_items(p..p + 1);
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Flushes any pending debounced inline edit immediately.
    pub fn flush_pending_edit(&mut self, cx: &mut Context<Self>) {
        self.edit_save_task = None;
        let Some((locale, raw_value)) = self.pending_edit.take() else {
            return;
        };
        let Some(key) = self.snapshot.as_ref().map(|s| s.key.clone()) else {
            return;
        };
        cx.emit(MessagePreviewModalEvent::SaveLocaleEdit {
            project_ix: self.project_ix,
            key,
            locale,
            raw_value,
        });
    }

    /// Updates the currently edited locale's value programmatically (used by tests).
    pub fn set_editing_value(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ref input) = self.edit_input {
            input.update(cx, |state, cx| {
                state.set_value(value.clone(), window, cx);
            });
        }
        if let Some(locale) = self.editing_locale.clone() {
            self.apply_inline_edit_value(&locale, value, window, cx);
            cx.notify();
        }
    }

    fn locale_index(&self, locale: &str) -> Option<usize> {
        self.snapshot
            .as_ref()?
            .locales
            .iter()
            .position(|e| e.locale == locale)
    }

    fn apply_inline_edit_value(
        &mut self,
        locale: &str,
        next: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(snapshot) = self.snapshot.as_mut() else {
            return false;
        };
        let key = snapshot.key.clone();
        let source_format = snapshot.source_format;
        let source_hash = snapshot
            .locales
            .iter()
            .find(|e| e.is_source)
            .and_then(|e| find_pattern_by_key(&e.resource, &key))
            .map(hash_pattern);

        let Some(entry) = snapshot.locales.iter_mut().find(|e| e.locale == locale) else {
            return false;
        };
        entry.raw_value = Some(next.clone());

        let mut parsed_ok = false;
        match parse_single_message_for_preview(source_format, locale, &key, &next) {
            Ok(parsed_res) => {
                self.edit_parse_error = None;
                for (mid, msg) in parsed_res.messages {
                    entry.resource.messages.insert(mid, msg);
                }
                if !entry.is_source {
                    entry.status =
                        classify_edited_preview_status(&entry.resource, &key, &next, source_hash);
                }
                snapshot.refresh_variables();
                parsed_ok = true;
            }
            Err(err) => {
                self.edit_parse_error = Some(err);
            }
        }

        self.pending_edit = Some((locale.to_string(), next));
        if parsed_ok {
            self.sync_var_fields(window, cx);
        }
        true
    }

    fn sync_var_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(new_specs) = self.snapshot.as_ref().map(|s| s.variables.clone()) else {
            return;
        };
        if self.var_fields.len() == new_specs.len()
            && self
                .var_fields
                .iter()
                .zip(&new_specs)
                .all(|(field, spec)| field.spec == *spec)
        {
            return;
        }

        let mut next_values = BTreeMap::new();
        for spec in &new_specs {
            let val = self
                .values
                .get(&spec.name)
                .cloned()
                .unwrap_or_else(|| spec.default_value.clone());
            next_values.insert(spec.name.clone(), val);
        }
        self.values = next_values;
        self.var_fields.clear();
        self._subscriptions.clear();

        for spec in &new_specs {
            let var_name = spec.name.clone();
            let placeholder = tf(
                keys::PREVIEW_MODAL_VAR_PLACEHOLDER,
                &[("name", var_name.as_str().into())],
            );
            let current_val = self
                .values
                .get(&var_name)
                .cloned()
                .unwrap_or_else(|| spec.default_value.clone());
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                state.set_value(current_val, window, cx);
                state
            });
            let sub = cx.subscribe_in(
                &input,
                window,
                move |this, state, event: &InputEvent, _window, cx| {
                    this.on_var_input_change(&var_name, state, event, cx);
                },
            );
            self._subscriptions.push(sub);
            self.var_fields.push(VariableField {
                spec: spec.clone(),
                input,
            });
        }
    }

    fn on_edit_input_change(
        &mut self,
        locale: &str,
        state: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let next = state.read(cx).value().to_string();
        if !self.apply_inline_edit_value(locale, next, window, cx) {
            return;
        }
        self.edit_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(INLINE_EDIT_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.flush_pending_edit(cx);
            });
        }));
        cx.notify();
    }

    /// Returns whether the collapsible variable schema form is currently expanded.
    pub fn is_schema_expanded(&self) -> bool {
        self.schema_expanded
    }

    /// Toggles the collapsible variable schema form.
    pub fn toggle_schema(&mut self, cx: &mut Context<Self>) {
        self.schema_expanded = !self.schema_expanded;
        cx.notify();
    }

    /// Returns the currently loaded message key, if any.
    pub fn current_key(&self) -> Option<&str> {
        self.snapshot.as_ref().map(|s| s.key.as_str())
    }

    /// Returns the current map of variable names to experiment values.
    pub fn variable_values(&self) -> &BTreeMap<String, String> {
        &self.values
    }

    /// Updates a single variable value programmatically (used by tests).
    pub fn set_variable_value(
        &mut self,
        name: &str,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.values.insert(name.to_string(), value.clone());
        if let Some(field) = self.var_fields.iter().find(|f| f.spec.name == name) {
            field.input.update(cx, |input, cx| {
                input.set_value(value, window, cx);
            });
        }
        cx.notify();
    }

    /// Resets all variable inputs back to their inferred sensible defaults.
    pub fn reset_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        self.values = snapshot.default_values();
        for field in &self.var_fields {
            let default_val = field.spec.default_value.clone();
            field.input.update(cx, |input, cx| {
                input.set_value(default_val, window, cx);
            });
        }
        cx.notify();
    }

    /// Evaluates the current message across all locales using the active variable values.
    pub fn rendered_previews(&self) -> Vec<(String, PreviewLocaleStatus, Option<String>)> {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return Vec::new();
        };
        snapshot
            .locales
            .iter()
            .map(|entry| {
                let text = if entry.status == PreviewLocaleStatus::Missing {
                    None
                } else {
                    render_message_key(&entry.resource, &snapshot.key, &self.values)
                };
                (entry.locale.clone(), entry.status, text)
            })
            .collect()
    }

    /// Flushes any pending inline edit and closes the split preview panel.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.flush_pending_edit(cx);
        self.editing_locale = None;
        self.edit_input = None;
        self.edit_sub = None;
        self.edit_parse_error = None;
        cx.emit(MessagePreviewModalEvent::Closed);
        cx.notify();
    }

    fn on_var_input_change(
        &mut self,
        var_name: &str,
        state: &Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let next = state.read(cx).value().to_string();
        if self.values.get(var_name).map(String::as_str) != Some(next.as_str()) {
            self.values.insert(var_name.to_string(), next);
            cx.notify();
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.function {
            return;
        }
        if event.keystroke.key.as_str() == "escape" {
            if self.editing_locale.is_some() {
                self.finish_editing(window, cx);
            } else {
                self.close(cx);
            }
            cx.stop_propagation();
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let key_text = self
            .snapshot
            .as_ref()
            .map(|s| s.key.clone())
            .unwrap_or_default();

        h_flex()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .flex_1()
                    .child(
                        Icon::new(IconName::Play)
                            .size_3p5()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .flex_shrink_0()
                            .child(t(keys::PREVIEW_MODAL_TITLE)),
                    )
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(SharedString::from(key_text)),
                    ),
            )
            .child(with_tooltip(
                "message-preview-close-tip",
                t(keys::TOOLTIP_MODAL_CLOSE),
                Button::new("message-preview-close-btn")
                    .accessibility_id("message-preview-modal.close")
                    .accessibility_label(t(keys::TOOLTIP_MODAL_CLOSE))
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close(cx);
                    })),
            ))
    }

    fn render_schema_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let var_count = self.var_fields.len();
        let chevron = if self.schema_expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let toggle_tip = t(keys::TOOLTIP_PREVIEW_SCHEMA_TOGGLE);
        let toggle_label = t(keys::PREVIEW_MODAL_SCHEMA_TOGGLE);
        let show_reset = self.schema_expanded && var_count > 0;

        v_flex()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.2))
            .child(
                h_flex()
                    .id("message-preview-schema-toggle")
                    .test_support()
                    .accessibility_id("message-preview-modal.schema.toggle")
                    .aria_label(toggle_tip.clone())
                    .tooltip(text_tooltip(toggle_tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .w_full()
                    .px_3()
                    .py_2()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().secondary.opacity(0.45)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_schema(cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(chevron)
                                    .size_3p5()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(toggle_label),
                            )
                            .child(
                                Tag::secondary()
                                    .xsmall()
                                    .child(SharedString::from(var_count.to_string())),
                            ),
                    )
                    .when(show_reset, |row| {
                        row.child(with_tooltip(
                            "message-preview-reset-tip",
                            t(keys::TOOLTIP_PREVIEW_SCHEMA_RESET),
                            Button::new("message-preview-reset-btn")
                                .accessibility_id("message-preview-modal.schema.reset")
                                .accessibility_label(t(keys::TOOLTIP_PREVIEW_SCHEMA_RESET))
                                .ghost()
                                .xsmall()
                                .label(t(keys::PREVIEW_MODAL_SCHEMA_RESET))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.reset_defaults(window, cx);
                                })),
                        ))
                    }),
            )
            .when(self.schema_expanded, |section| {
                section.child(self.render_schema_body(cx))
            })
    }

    fn render_schema_body(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.var_fields.is_empty() {
            return div()
                .id("message-preview-schema-empty")
                .test_support()
                .accessibility_id("message-preview-modal.schema.empty")
                .px_4()
                .pb_3()
                .pt_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::PREVIEW_MODAL_SCHEMA_EMPTY))
                .into_any_element();
        }

        let mut rows = Vec::with_capacity(self.var_fields.len());
        for (ix, field) in self.var_fields.iter().enumerate() {
            rows.push(self.render_variable_row(ix, field, cx));
        }

        v_flex()
            .id("message-preview-schema-body")
            .test_support()
            .accessibility_id("message-preview-modal.schema.body")
            .max_h(px(SCHEMA_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .px_3()
            .pb_3()
            .pt_1()
            .gap_2()
            .children(rows)
            .into_any_element()
    }

    fn render_variable_row(
        &self,
        ix: usize,
        field: &VariableField,
        cx: &Context<Self>,
    ) -> AnyElement {
        let var_name = field.spec.name.clone();
        let is_number = field.spec.kind == VariableKind::Number;
        let hints_label = if field.spec.variant_hints.is_empty() {
            None
        } else {
            let joined = field.spec.variant_hints.join(", ");
            Some(tf(
                keys::PREVIEW_MODAL_SCHEMA_HINTS,
                &[("hints", joined.as_str().into())],
            ))
        };
        let aria = tf(
            keys::PREVIEW_MODAL_VAR_ARIA,
            &[("name", var_name.as_str().into())],
        );
        let tip = tf(
            keys::TOOLTIP_PREVIEW_VAR_INPUT,
            &[("name", var_name.as_str().into())],
        );

        h_flex()
            .w_full()
            .items_start()
            .gap_3()
            .child(
                v_flex()
                    .w(px(160.))
                    .flex_shrink_0()
                    .pt_1()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(SharedString::from(format!("${var_name}"))),
                            )
                            .when(is_number, |row| {
                                row.child(
                                    Tag::secondary()
                                        .xsmall()
                                        .child(t(keys::PREVIEW_MODAL_SCHEMA_KIND_NUMBER)),
                                )
                            }),
                    )
                    .when_some(hints_label, |col, hint| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(SharedString::from(hint)),
                        )
                    }),
            )
            .child(
                div()
                    .id(("message-preview-var-wrap", ix))
                    .flex_1()
                    .min_w_0()
                    .tooltip(text_tooltip(tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Input::new(&field.input)
                            .accessibility_id(format!("message-preview-modal.var.{var_name}"))
                            .aria_label(aria)
                            .small(),
                    ),
            )
            .into_any_element()
    }

    fn render_translations_list(&self, cx: &Context<Self>) -> AnyElement {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return div().into_any_element();
        };

        if snapshot.locales.is_empty() {
            return div()
                .px_4()
                .py_8()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::PREVIEW_MODAL_LOCALES_EMPTY))
                .into_any_element();
        }

        let view = cx.entity().clone();
        div()
            .id("message-preview-locale-list")
            .test_support()
            .accessibility_id("message-preview-modal.locale-list")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                list(self.list_state.clone(), move |ix, _window, cx| {
                    view.update(cx, |this, cx| this.render_virtual_locale_row(ix, cx))
                })
                .size_full(),
            )
            .vertical_scrollbar(&self.list_state)
            .into_any_element()
    }

    fn render_virtual_locale_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return div().into_any_element();
        };
        let Some(entry) = snapshot.locales.get(ix) else {
            return div().into_any_element();
        };
        let is_first = ix == 0;
        let is_last = ix + 1 == snapshot.locales.len();
        div()
            .w_full()
            .px_3()
            .when(is_first, |el| el.pt_3())
            .pb(if is_last { px(12.) } else { px(8.) })
            .child(self.render_locale_preview_row(ix, &snapshot.key, entry, cx))
            .into_any_element()
    }

    fn render_locale_preview_row(
        &self,
        ix: usize,
        key: &str,
        entry: &PreviewLocaleEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (status_label, status_color) = status_badge_style(entry.status, cx);
        let is_editing = self.editing_locale.as_deref() == Some(entry.locale.as_str());
        let rendered = if entry.status == PreviewLocaleStatus::Missing {
            None
        } else {
            render_message_key(&entry.resource, key, &self.values)
        };

        let (display_text, is_muted) = match rendered {
            None => (t(keys::PREVIEW_MODAL_MISSING_TEXT), true),
            Some(text) if text.trim().is_empty() => (t(keys::PREVIEW_MODAL_EMPTY_TEXT), true),
            Some(text) => (text, false),
        };

        if is_editing && let Some(ref edit_input) = self.edit_input {
            let done_tip = t(keys::TOOLTIP_PREVIEW_EDIT_DONE);
            let parse_err = self.edit_parse_error.clone();
            return v_flex()
                .id(("message-preview-locale-row", ix))
                .test_support()
                .accessibility_id(format!("message-preview-modal.locale.{}", entry.locale))
                .w_full()
                .px_3()
                .py_2p5()
                .gap_2()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().primary)
                .bg(cx.theme().primary.opacity(0.05))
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
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().foreground)
                                        .child(SharedString::from(entry.locale.clone())),
                                )
                                .child(status_chip(status_label, status_color, cx)),
                        )
                        .child(with_tooltip(
                            ("preview-edit-done-tip", ix),
                            done_tip.clone(),
                            Button::new(("preview-edit-done", ix))
                                .accessibility_id("message-preview-modal.edit-done")
                                .accessibility_label(done_tip)
                                .xsmall()
                                .primary()
                                .label(t(keys::PREVIEW_EDIT_DONE_BTN))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.finish_editing(window, cx);
                                })),
                        )),
                )
                .child(
                    Textarea::new(edit_input)
                        .accessibility_id(format!("message-preview-modal.edit.{}", entry.locale))
                        .aria_label(tf(
                            keys::PREVIEW_EDIT_PLACEHOLDER,
                            &[("locale", entry.locale.as_str().into())],
                        ))
                        .h(px(84.))
                        .w_full(),
                )
                .when_some(parse_err, |this, err| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().danger)
                            .child(SharedString::from(err)),
                    )
                })
                .into_any_element();
        }

        let aria = format!("{}: {}", entry.locale, display_text);
        let edit_tip = tf(
            keys::TOOLTIP_PREVIEW_CLICK_TO_EDIT,
            &[("locale", entry.locale.as_str().into())],
        );
        let loc_for_click = entry.locale.clone();

        v_flex()
            .id(("message-preview-locale-row", ix))
            .test_support()
            .accessibility_id(format!("message-preview-modal.locale.{}", entry.locale))
            .aria_label(aria)
            .tooltip(text_tooltip(edit_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .w_full()
            .px_3()
            .py_2p5()
            .gap_1()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(if entry.is_source {
                cx.theme().primary.opacity(0.45)
            } else {
                cx.theme().border
            })
            .bg(if entry.is_source {
                cx.theme().primary.opacity(0.06)
            } else {
                cx.theme().background
            })
            .cursor_pointer()
            .hover(|s| s.border_color(cx.theme().primary.opacity(0.75)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.start_editing_locale(&loc_for_click, window, cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(SharedString::from(entry.locale.clone())),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(status_chip(status_label, status_color, cx))
                            .child(
                                Icon::new(IconName::Pencil)
                                    .size_3()
                                    .text_color(cx.theme().muted_foreground),
                            ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .text_sm()
                    .text_color(if is_muted {
                        cx.theme().muted_foreground
                    } else {
                        cx.theme().foreground
                    })
                    .child(SharedString::from(display_text)),
            )
            .into_any_element()
    }
}

fn classify_edited_preview_status(
    resource: &polyglot_lib::LocaleResource,
    key: &str,
    raw_value: &str,
    source_hash: Option<u64>,
) -> PreviewLocaleStatus {
    let Some(pat) = find_pattern_by_key(resource, key) else {
        return PreviewLocaleStatus::Missing;
    };
    let h = hash_pattern(pat);
    if raw_value.trim().is_empty() || source_hash == Some(h) {
        PreviewLocaleStatus::Untranslated
    } else {
        PreviewLocaleStatus::Translated
    }
}

fn status_badge_style(status: PreviewLocaleStatus, cx: &App) -> (String, Hsla) {
    match status {
        PreviewLocaleStatus::Source => (t(keys::PREVIEW_MODAL_STATUS_SOURCE), cx.theme().primary),
        PreviewLocaleStatus::Translated => {
            (t(keys::PREVIEW_MODAL_STATUS_TRANSLATED), cx.theme().success)
        }
        PreviewLocaleStatus::Untranslated => (
            t(keys::PREVIEW_MODAL_STATUS_UNTRANSLATED),
            cx.theme().warning,
        ),
        PreviewLocaleStatus::Missing => (t(keys::PREVIEW_MODAL_STATUS_MISSING), cx.theme().danger),
    }
}

fn status_chip(label: String, color: Hsla, cx: &App) -> impl IntoElement {
    div()
        .px_1p5()
        .py_0p5()
        .rounded(cx.theme().radius)
        .bg(color.opacity(0.14))
        .border_1()
        .border_color(color.opacity(0.35))
        .text_xs()
        .text_color(color)
        .child(label)
}

impl Render for MessagePreviewModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("message-preview-panel")
            .test_support()
            .accessibility_id("message-preview-modal.panel")
            .size_full()
            .overflow_hidden()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_key_down))
            .child(self.render_header(cx))
            .child(self.render_schema_section(cx))
            .child(self.render_translations_list(cx))
    }
}
