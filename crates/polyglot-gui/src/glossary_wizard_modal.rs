//! Centered multi-step modal wizard for creating a new CAT glossary (Protected Terms,
//! Terminology or Forbidden Terms) with optional source-message candidate scanning.

use crate::i18n::{keys, t};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div, list,
    px,
};
use polyglot_core::{
    GlossaryKind, GlossaryScope, GlossaryTermUpsert, ProtectedTermCandidate, TranslationStore,
};
use std::collections::HashSet;
use std::path::PathBuf;

const MODAL_WIDTH_PX: f32 = 600.0;
const LIST_OVERDRAW_PX: f32 = 300.0;

/// Events emitted by [`GlossaryWizardModal`] back to [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlossaryWizardEvent {
    Closed,
    Created {
        project_root: PathBuf,
        glossary_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WizardStep {
    Basics,
    SeedTerms,
}

/// Centered modal wizard for creating a new glossary.
pub struct GlossaryWizardModal {
    focus_handle: FocusHandle,
    project_root: Option<PathBuf>,
    workspace_root: Option<PathBuf>,
    source_locale: String,
    step: WizardStep,
    kind: GlossaryKind,
    scope: GlossaryScope,
    name_input: Entity<InputState>,
    desc_input: Entity<InputState>,
    candidates: Vec<ProtectedTermCandidate>,
    candidates_list_state: ListState,
    selected_terms: HashSet<String>,
    error_message: Option<String>,
}

impl Focusable for GlossaryWizardModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<GlossaryWizardEvent> for GlossaryWizardModal {}

impl GlossaryWizardModal {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::GLOSSARY_WIZARD_NAME_PLACEHOLDER))
        });
        let desc_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::GLOSSARY_WIZARD_DESC_PLACEHOLDER))
        });
        Self {
            focus_handle,
            project_root: None,
            workspace_root: None,
            source_locale: "en".to_string(),
            step: WizardStep::Basics,
            kind: GlossaryKind::Protected,
            scope: GlossaryScope::Project,
            name_input,
            desc_input,
            candidates: Vec::new(),
            candidates_list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            selected_terms: HashSet::new(),
            error_message: None,
        }
    }

    pub fn open_for_project(
        &mut self,
        project_root: PathBuf,
        workspace_root: Option<PathBuf>,
        default_scope: GlossaryScope,
        source_locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_root = Some(project_root);
        self.workspace_root = workspace_root;
        self.source_locale = source_locale;
        self.step = WizardStep::Basics;
        self.kind = GlossaryKind::Protected;
        self.scope = if default_scope == GlossaryScope::Workspace && self.workspace_root.is_none() {
            GlossaryScope::Project
        } else {
            default_scope
        };
        self.candidates.clear();
        self.candidates_list_state.reset(0);
        self.selected_terms.clear();
        self.error_message = None;
        self.name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.desc_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.name_input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    fn go_to_seed_step(&mut self, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.error_message = Some("Please enter a glossary name".to_string());
            cx.notify();
            return;
        }
        self.error_message = None;
        self.candidates.clear();
        self.candidates_list_state.reset(0);
        self.selected_terms.clear();

        if self.kind == GlossaryKind::Protected
            && let Some(root) = &self.project_root
            && let Ok(store) = TranslationStore::open_default()
            && let Ok(Some(proj)) = store.get_project_by_root(root)
            && let Ok(found) = store.suggest_protected_terms(proj.id, 40)
        {
            for c in &found {
                if !c.already_protected {
                    self.selected_terms.insert(c.term.clone());
                }
            }
            self.candidates = found;
        }
        self.candidates_list_state.reset(self.candidates.len());
        self.step = WizardStep::SeedTerms;
        cx.notify();
    }

    fn create_glossary(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        let name = self.name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.error_message = Some("Please enter a glossary name".to_string());
            cx.notify();
            return;
        }
        let desc = self.desc_input.read(cx).value().trim().to_string();
        let Ok(mut store) = TranslationStore::open_default() else {
            self.error_message = Some("Could not open translation database".to_string());
            cx.notify();
            return;
        };
        let project_id = store
            .get_project_by_root(&root)
            .ok()
            .flatten()
            .map(|p| p.id);

        let is_global = self.scope == GlossaryScope::Global;
        let ws_root = (self.scope == GlossaryScope::Workspace)
            .then_some(self.workspace_root.as_deref())
            .flatten();
        let attach_pid = (self.scope == GlossaryScope::Project)
            .then_some(project_id)
            .flatten();

        match store.create_glossary_with_workspace(
            &name,
            self.kind,
            &self.source_locale,
            (!desc.is_empty()).then_some(desc.as_str()),
            is_global,
            ws_root,
            attach_pid,
        ) {
            Ok(glossary) => {
                if !self.selected_terms.is_empty() {
                    let upserts: Vec<GlossaryTermUpsert> = self
                        .candidates
                        .iter()
                        .filter(|c| self.selected_terms.contains(&c.term))
                        .map(|c| GlossaryTermUpsert {
                            term: c.term.clone(),
                            definition: Some(format!("{:?}", c.category)),
                            ..GlossaryTermUpsert::default()
                        })
                        .collect();
                    let _ = store.upsert_glossary_terms(&glossary.id, &upserts, None);
                }
                cx.emit(GlossaryWizardEvent::Created {
                    project_root: root,
                    glossary_id: glossary.id,
                });
            }
            Err(err) => {
                self.error_message = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key.as_str() == "escape" {
            cx.emit(GlossaryWizardEvent::Closed);
            cx.stop_propagation();
        }
    }

    fn render_kind_card(
        &self,
        kind: GlossaryKind,
        icon: IconName,
        title: String,
        desc: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.kind == kind;
        let id = format!("glossary-wizard-kind-{}", kind.as_str());
        let acc_id = format!("glossary-wizard.kind.{}", kind.as_str());
        h_flex()
            .id(id)
            .accessibility_id(acc_id)
            .aria_label(title.clone())
            .w_full()
            .items_start()
            .gap_3()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(if selected {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if selected {
                cx.theme().list_active
            } else {
                cx.theme().background
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.kind = kind;
                cx.notify();
            }))
            .child(Icon::new(icon).small().text_color(if selected {
                cx.theme().primary
            } else {
                cx.theme().muted_foreground
            }))
            .child(
                v_flex()
                    .flex_1()
                    .gap_0p5()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc),
                    ),
            )
            .into_any_element()
    }

    fn render_basics_step(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .w_full()
            .gap_3()
            .child(self.render_kind_card(
                GlossaryKind::Protected,
                IconName::Lock,
                t(keys::GLOSSARY_KIND_PROTECTED),
                t(keys::GLOSSARY_KIND_PROTECTED_DESC),
                cx,
            ))
            .child(self.render_kind_card(
                GlossaryKind::Terminology,
                IconName::Languages,
                t(keys::GLOSSARY_KIND_TERMINOLOGY),
                t(keys::GLOSSARY_KIND_TERMINOLOGY_DESC),
                cx,
            ))
            .child(self.render_kind_card(
                GlossaryKind::Forbidden,
                IconName::CircleX,
                t(keys::GLOSSARY_KIND_FORBIDDEN),
                t(keys::GLOSSARY_KIND_FORBIDDEN_DESC),
                cx,
            ))
            .child(
                Input::new(&self.name_input)
                    .accessibility_id("glossary-wizard.name")
                    .small()
                    .w_full(),
            )
            .child(
                Input::new(&self.desc_input)
                    .accessibility_id("glossary-wizard.description")
                    .small()
                    .w_full(),
            )
            .child(self.render_scope_selector(cx))
            .into_any_element()
    }

    fn render_scope_selector(&self, cx: &mut Context<Self>) -> AnyElement {
        let make_btn = |scope: GlossaryScope,
                        id: &'static str,
                        acc_id: &'static str,
                        label: String,
                        cx: &mut Context<Self>| {
            let active = self.scope == scope;
            let btn = Button::new(id)
                .accessibility_id(acc_id)
                .accessibility_label(label.clone())
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.scope = scope;
                    cx.notify();
                }));
            if active { btn.primary() } else { btn.outline() }
        };

        let mut btns = h_flex().items_center().gap_1p5().child(make_btn(
            GlossaryScope::Project,
            "glossary-wizard-scope-project",
            "glossary-wizard.scope.project",
            t(keys::GLOSSARY_SCOPE_PROJECT),
            cx,
        ));
        if self.workspace_root.is_some() {
            btns = btns.child(make_btn(
                GlossaryScope::Workspace,
                "glossary-wizard-scope-workspace",
                "glossary-wizard.scope.workspace",
                t(keys::GLOSSARY_SCOPE_WORKSPACE),
                cx,
            ));
        }
        btns = btns.child(make_btn(
            GlossaryScope::Global,
            "glossary-wizard-scope-global",
            "glossary-wizard.scope.global",
            t(keys::GLOSSARY_SCOPE_GLOBAL),
            cx,
        ));

        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::GLOSSARY_SCOPE_LABEL)),
            )
            .child(btns)
            .into_any_element()
    }

    fn render_candidate_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(cand) = self.candidates.get(ix) else {
            return div().into_any_element();
        };
        let checked = self.selected_terms.contains(&cand.term);
        let term_key = cand.term.clone();
        h_flex()
            .id(("glossary-cand-row", ix))
            .accessibility_id(format!("glossary-wizard.candidate.{ix}"))
            .aria_label(cand.term.clone())
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .when(checked, |el| el.bg(cx.theme().list_active))
            .hover(|s| s.bg(cx.theme().list_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.selected_terms.contains(&term_key) {
                    this.selected_terms.remove(&term_key);
                } else {
                    this.selected_terms.insert(term_key.clone());
                }
                cx.notify();
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(if checked {
                            IconName::CircleCheck
                        } else {
                            IconName::Circle
                        })
                        .xsmall()
                        .text_color(if checked {
                            cx.theme().primary
                        } else {
                            cx.theme().muted_foreground
                        }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(cx.theme().foreground)
                            .child(cand.term.clone()),
                    )
                    .child(
                        Tag::secondary()
                            .xsmall()
                            .child(format!("{:?}", cand.category)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{}x", cand.occurrences)),
            )
            .into_any_element()
    }

    fn render_seed_step(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.candidates.is_empty() {
            return div()
                .py_6()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::GLOSSARY_WIZARD_NO_CANDIDATES))
                .into_any_element();
        }

        let list_h = (self.candidates.len() as f32 * 36.0).clamp(48.0, 280.0);
        let view = cx.entity().clone();
        let list = div()
            .id("glossary-wizard-candidates")
            .accessibility_id("glossary-wizard.candidates")
            .relative()
            .w_full()
            .h(px(list_h))
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(6.))
            .overflow_hidden()
            .child(
                list(
                    self.candidates_list_state.clone(),
                    move |ix, _window, cx| {
                        view.update(cx, |this, cx| this.render_candidate_row(ix, cx))
                    },
                )
                .size_full(),
            )
            .vertical_scrollbar(&self.candidates_list_state);

        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::GLOSSARY_WIZARD_SEED_SCAN)),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("glossary-wizard-select-all")
                                    .accessibility_id("glossary-wizard.select-all")
                                    .ghost()
                                    .xsmall()
                                    .label(t(keys::GLOSSARY_WIZARD_SELECT_ALL))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.selected_terms = this
                                            .candidates
                                            .iter()
                                            .map(|c| c.term.clone())
                                            .collect();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("glossary-wizard-clear-all")
                                    .accessibility_id("glossary-wizard.clear-all")
                                    .ghost()
                                    .xsmall()
                                    .label(t(keys::GLOSSARY_WIZARD_CLEAR_ALL))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.selected_terms.clear();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(list)
            .into_any_element()
    }
}

impl Render for GlossaryWizardModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.step {
            WizardStep::Basics => self.render_basics_step(cx),
            WizardStep::SeedTerms => self.render_seed_step(cx),
        };

        div()
            .id("glossary-wizard-backdrop")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().overlay)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.emit(GlossaryWizardEvent::Closed);
                }),
            )
            .child(
                v_flex()
                    .id("glossary-wizard-modal")
                    .accessibility_id("glossary-wizard.modal")
                    .aria_label(t(keys::GLOSSARY_WIZARD_TITLE))
                    .w(px(MODAL_WIDTH_PX))
                    .bg(cx.theme().popover)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(px(10.))
                    .shadow_lg()
                    .p_5()
                    .gap_4()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(t(keys::GLOSSARY_WIZARD_TITLE)),
                            )
                            .child(
                                Button::new("glossary-wizard-close")
                                    .accessibility_id("glossary-wizard.close")
                                    .accessibility_label(t(keys::DIALOG_CLOSE_BTN))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::X)
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(GlossaryWizardEvent::Closed);
                                    })),
                            ),
                    )
                    .child(body)
                    .when_some(self.error_message.clone(), |col, err| {
                        col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .justify_end()
                            .gap_2()
                            .when(self.step == WizardStep::SeedTerms, |row| {
                                row.child(
                                    Button::new("glossary-wizard-back")
                                        .accessibility_id("glossary-wizard.back")
                                        .accessibility_label(t(keys::GLOSSARY_WIZARD_BACK_BTN))
                                        .small()
                                        .label(t(keys::GLOSSARY_WIZARD_BACK_BTN))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.step = WizardStep::Basics;
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(if self.step == WizardStep::Basics {
                                Button::new("glossary-wizard-next")
                                    .accessibility_id("glossary-wizard.next")
                                    .accessibility_label(t(keys::GLOSSARY_WIZARD_NEXT_BTN))
                                    .primary()
                                    .small()
                                    .label(t(keys::GLOSSARY_WIZARD_NEXT_BTN))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.go_to_seed_step(cx);
                                    }))
                            } else {
                                Button::new("glossary-wizard-create")
                                    .accessibility_id("glossary-wizard.create")
                                    .accessibility_label(t(keys::GLOSSARY_WIZARD_CREATE_BTN))
                                    .primary()
                                    .small()
                                    .label(t(keys::GLOSSARY_WIZARD_CREATE_BTN))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.create_glossary(cx);
                                    }))
                            }),
                    ),
            )
    }
}
