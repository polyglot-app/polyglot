//! Modal dialog for live previewing a localization message and all of its translations
//! with interactive variable experimentation.

use crate::i18n::{keys, t, tf};
use crate::{text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, list, px,
};
use polyglot_core::{
    MessagePreviewSnapshot, MessageVariableSpec, PreviewLocaleEntry, PreviewLocaleStatus,
    VariableKind, render_message_key,
};
use std::collections::BTreeMap;

const MODAL_WIDTH_PX: f32 = 640.0;
const MODAL_MAX_HEIGHT_PX: f32 = 660.0;
const SCHEMA_MAX_HEIGHT_PX: f32 = 220.0;
const LIST_OVERDRAW_PX: f32 = 300.0;

/// Events emitted by [`MessagePreviewModal`] to [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessagePreviewModalEvent {
    /// Emitted when the preview modal is dismissed.
    Closed,
}

struct VariableField {
    spec: MessageVariableSpec,
    input: Entity<InputState>,
}

/// Centered modal dialog showing live-formatted previews of a message across all locales,
/// plus a collapsible variable schema form (collapsed by default).
pub struct MessagePreviewModal {
    focus_handle: FocusHandle,
    snapshot: Option<MessagePreviewSnapshot>,
    schema_expanded: bool,
    values: BTreeMap<String, String>,
    var_fields: Vec<VariableField>,
    list_state: ListState,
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
            snapshot: None,
            schema_expanded: false,
            values: BTreeMap::new(),
            var_fields: Vec::new(),
            list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            _subscriptions: Vec::new(),
        }
    }

    /// Loads `snapshot` into the modal, resets the schema form to collapsed with sensible defaults,
    /// and focuses the modal so `Escape` dismisses it immediately.
    pub fn open(
        &mut self,
        snapshot: MessagePreviewSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    fn close(&mut self, cx: &mut Context<Self>) {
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.function {
            return;
        }
        if event.keystroke.key.as_str() == "escape" {
            self.close(cx);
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

        let list_h = (snapshot.locales.len() as f32 * 88.0 + 16.0).clamp(120.0, 360.0);
        let view = cx.entity().clone();
        div()
            .id("message-preview-locale-list")
            .test_support()
            .accessibility_id("message-preview-modal.locale-list")
            .relative()
            .flex_1()
            .min_h(px(120.))
            .h(px(list_h))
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

    fn render_virtual_locale_row(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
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
        cx: &Context<Self>,
    ) -> AnyElement {
        let (status_label, status_color) = status_badge_style(entry.status, cx);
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

        let aria = format!("{}: {}", entry.locale, display_text);

        v_flex()
            .id(("message-preview-locale-row", ix))
            .test_support()
            .accessibility_id(format!("message-preview-modal.locale.{}", entry.locale))
            .aria_label(aria)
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
                    .child(status_chip(status_label, status_color, cx)),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let panel_w = MODAL_WIDTH_PX.min((f32::from(viewport.width) - 32.0).max(300.0));
        let panel_max_h = MODAL_MAX_HEIGHT_PX.min((f32::from(viewport.height) - 48.0).max(280.0));

        div()
            .id("message-preview-overlay")
            .test_support()
            .accessibility_id("message-preview-modal.overlay")
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().background.opacity(0.45))
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close(cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                v_flex()
                    .id("message-preview-panel")
                    .test_support()
                    .accessibility_id("message-preview-modal.panel")
                    .w(px(panel_w))
                    .max_h(px(panel_max_h))
                    .overflow_hidden()
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().popover)
                    .text_color(cx.theme().popover_foreground)
                    .shadow_xl()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(self.render_header(cx))
                    .child(self.render_schema_section(cx))
                    .child(self.render_translations_list(cx)),
            )
    }
}
