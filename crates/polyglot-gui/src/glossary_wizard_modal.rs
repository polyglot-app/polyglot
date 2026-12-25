//! Centered modal for creating a new CAT glossary (Protected Terms, Terminology or
//! Forbidden Terms).

use crate::i18n::{keys, t};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use polyglot_lib::{GlossaryKind, GlossaryScope, TranslationStore};
use std::path::PathBuf;

const MODAL_WIDTH_PX: f32 = 600.0;

/// Events emitted by [`GlossaryWizardModal`] back to [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlossaryWizardEvent {
    /// Emitted when the modal is dismissed without creating a glossary.
    Closed,
    /// Emitted after a new glossary is successfully persisted.
    Created {
        /// Root directory of the project that initiated creation.
        project_root: PathBuf,
        /// Identifier of the newly created glossary.
        glossary_id: String,
    },
}

/// Centered modal for creating a new glossary.
pub struct GlossaryWizardModal {
    focus_handle: FocusHandle,
    project_root: Option<PathBuf>,
    workspace_root: Option<PathBuf>,
    source_locale: String,
    kind: GlossaryKind,
    scope: GlossaryScope,
    name_input: Entity<InputState>,
    desc_input: Entity<InputState>,
    error_message: Option<String>,
}

impl Focusable for GlossaryWizardModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<GlossaryWizardEvent> for GlossaryWizardModal {}

impl GlossaryWizardModal {
    /// Creates a new [`GlossaryWizardModal`] with default form state.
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
            kind: GlossaryKind::Protected,
            scope: GlossaryScope::Project,
            name_input,
            desc_input,
            error_message: None,
        }
    }

    /// Opens the modal for a project, resetting form fields and focusing the name input.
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
        self.kind = GlossaryKind::Protected;
        self.scope = if default_scope == GlossaryScope::Workspace && self.workspace_root.is_none() {
            GlossaryScope::Project
        } else {
            default_scope
        };
        self.error_message = None;
        self.name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.desc_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.name_input.update(cx, |i, cx| i.focus(window, cx));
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
            .child(self.render_scope_selector(cx))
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
}

impl Render for GlossaryWizardModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.render_basics_step(cx);

        div()
            .id("glossary-wizard-backdrop")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().overlay)
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.emit(GlossaryWizardEvent::Closed);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                cx.stop_propagation();
            })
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
                        h_flex().w_full().justify_end().gap_2().child(
                            Button::new("glossary-wizard-create")
                                .accessibility_id("glossary-wizard.create")
                                .accessibility_label(t(keys::GLOSSARY_WIZARD_CREATE_BTN))
                                .primary()
                                .small()
                                .label(t(keys::GLOSSARY_WIZARD_CREATE_BTN))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.create_glossary(cx);
                                })),
                        ),
                    ),
            )
    }
}
