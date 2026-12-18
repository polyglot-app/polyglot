//! Center-pane CAT Glossary Editor view for Protected Terms, Terminology and Forbidden Terms.

use crate::i18n::{keys, t, tf};
use crate::with_tooltip;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ListAlignment, ListOffset, ListState, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    list, px,
};
use polyglot_core::{
    GlossaryKind, GlossaryRecord, GlossaryScope, GlossaryTermRecord, GlossaryTermUpsert,
    TranslationStore,
};
use std::path::PathBuf;

/// Vertical overdraw (in pixels) pre-rendered above and below the visible viewport.
const LIST_OVERDRAW_PX: f32 = 400.0;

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
    glossary: Option<GlossaryRecord>,
    terms: Vec<GlossaryTermRecord>,
    list_state: ListState,
    filter_input: Entity<InputState>,
    new_term_input: Entity<InputState>,
    new_def_input: Entity<InputState>,
    new_replacement_input: Entity<InputState>,
    filter_query: String,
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
            glossary: None,
            terms: Vec::new(),
            list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            filter_input,
            new_term_input,
            new_def_input,
            new_replacement_input,
            filter_query: String::new(),
            status_message: None,
            _subscriptions: vec![filter_sub, term_sub],
        }
    }

    pub fn load_glossary(
        &mut self,
        project_root: Option<PathBuf>,
        workspace_root: Option<PathBuf>,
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
        if same_glossary {
            self.sync_list_preserving_scroll(prev_len, prev_scroll, None);
        } else {
            self.list_state.reset(self.terms.len());
        }
        cx.notify();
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
                &g.id,
                cx,
            );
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

    fn scan_and_add_candidates(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(glossary)) = (self.project_root.clone(), self.glossary.clone())
        else {
            return;
        };
        let Ok(mut store) = TranslationStore::open_default() else {
            return;
        };
        let Ok(Some(proj)) = store.get_project_by_root(&root) else {
            return;
        };
        let Ok(candidates) = store.suggest_protected_terms(proj.id, 30) else {
            return;
        };
        let upserts: Vec<GlossaryTermUpsert> = candidates
            .into_iter()
            .filter(|c| !c.already_protected)
            .map(|c| GlossaryTermUpsert {
                term: c.term,
                definition: Some(format!("{:?} ({}x in source)", c.category, c.occurrences)),
                ..GlossaryTermUpsert::default()
            })
            .collect();
        if upserts.is_empty() {
            self.status_message = Some(t(keys::GLOSSARY_WIZARD_NO_CANDIDATES));
        } else {
            let count = upserts.len();
            let _ = store.upsert_glossary_terms(&glossary.id, &upserts, None);
            self.status_message = Some(format!("Added {count} candidate term(s)"));
            self.reload(cx);
            cx.emit(GlossaryViewEvent::GlossariesChanged);
        }
        cx.notify();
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

    fn change_scope(&mut self, scope: GlossaryScope, cx: &mut Context<Self>) {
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_scope(scope, cx);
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
            .hover(|s| s.bg(cx.theme().list_hover))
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
            .context_menu(move |menu, _window, _cx| {
                let view = view_entity.clone();
                let term_text = term_for_del.clone();
                menu.item(
                    PopupMenuItem::new(t(keys::GLOSSARY_CTX_DELETE_TERM))
                        .icon(IconName::Trash)
                        .danger()
                        .on_click(move |_, _window, cx| {
                            view.update(cx, |this, cx| {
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
                                    .when(kind == GlossaryKind::Protected, |row| {
                                        row.child(with_tooltip(
                                            "glossary-scan-tip",
                                            t(keys::GLOSSARY_SCAN_CANDIDATES_BTN),
                                            Button::new("glossary-scan-btn")
                                                .accessibility_id("glossary.scan-candidates")
                                                .accessibility_label(t(
                                                    keys::GLOSSARY_SCAN_CANDIDATES_BTN,
                                                ))
                                                .xsmall()
                                                .icon(IconName::Search)
                                                .label(t(keys::GLOSSARY_SCAN_CANDIDATES_BTN))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.scan_and_add_candidates(cx);
                                                })),
                                        ))
                                    })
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
