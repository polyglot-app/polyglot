//! Visual GUI and direct TOML editor for workspace `polyglot.toml` manifests.

use crate::highlighter::{PolyglotLanguage, polyglot_highlighter_factory};
use crate::i18n::{keys, t};
use crate::settings::ConfigEditorMode;
use crate::{text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use polyglot_lib::{PolyglotManifest, WorkspaceConfig, WorkspaceTable};
use std::path::{Path, PathBuf};

/// Events emitted by [`WorkspaceConfigEditorView`] back to `PolyglotStudio`.
#[derive(Debug, Clone)]
pub enum WorkspaceConfigEditorEvent {
    /// User updated workspace metadata or members in GUI mode.
    Changed {
        workspace_ix: usize,
        config_path: PathBuf,
        config: WorkspaceConfig,
    },
    /// User edited raw TOML text in direct TOML mode.
    TomlChanged {
        workspace_ix: usize,
        config_path: PathBuf,
        content: String,
    },
    /// User clicked Close to return to the Workspace overview.
    Close,
}

/// Center-pane editor for a workspace's `polyglot.toml` supporting both GUI and direct TOML modes.
pub struct WorkspaceConfigEditorView {
    workspace_ix: Option<usize>,
    config_path: Option<PathBuf>,
    root_dir: Option<PathBuf>,
    config: WorkspaceConfig,
    mode: ConfigEditorMode,
    load_error: Option<String>,
    validation_error: Option<String>,
    syncing: bool,

    name_input: Entity<InputState>,
    add_member_input: Entity<InputState>,
    toml_editor: Entity<EditorState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<WorkspaceConfigEditorEvent> for WorkspaceConfigEditorView {}

impl WorkspaceConfigEditorView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::WS_CONFIG_FIELD_NAME_PLACEHOLDER))
        });
        let add_member_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::WS_CONFIG_ADD_MEMBER_PLACEHOLDER))
        });
        let toml_editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx);
            state.set_highlighter_factory(polyglot_highlighter_factory(), cx);
            state.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
            state
        });

        let name_sub = cx.subscribe_in(&name_input, window, Self::on_name_input_event);
        let add_sub = cx.subscribe_in(&add_member_input, window, Self::on_add_member_input_event);
        let toml_sub = cx.subscribe_in(&toml_editor, window, Self::on_toml_editor_event);

        Self {
            workspace_ix: None,
            config_path: None,
            root_dir: None,
            config: WorkspaceConfig {
                version: 1,
                workspace: WorkspaceTable {
                    name: None,
                    glossaries_dir: None,
                    members: Vec::new(),
                },
            },
            mode: ConfigEditorMode::Gui,
            load_error: None,
            validation_error: None,
            syncing: false,
            name_input,
            add_member_input,
            toml_editor,
            _subscriptions: vec![name_sub, add_sub, toml_sub],
        }
    }

    /// Loads a workspace `polyglot.toml` into the editor in the requested mode.
    pub fn load_workspace(
        &mut self,
        workspace_ix: usize,
        config_path: &Path,
        mode: ConfigEditorMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace_ix = Some(workspace_ix);
        self.config_path = Some(config_path.to_path_buf());
        self.root_dir = config_path.parent().map(Path::to_path_buf);
        self.mode = mode;
        self.validation_error = None;

        let raw = match std::fs::read_to_string(config_path) {
            Ok(content) => content,
            Err(err) => {
                self.load_error = Some(err.to_string());
                self.sync_inputs_from_state("", window, cx);
                cx.notify();
                return;
            }
        };

        match WorkspaceConfig::from_toml_str(&raw, config_path) {
            Ok(cfg) => {
                self.config = cfg;
                self.load_error = None;
            }
            Err(err) => {
                self.load_error = Some(err.to_string());
            }
        }

        self.sync_inputs_from_state(&raw, window, cx);
        cx.notify();
    }

    /// Updates the inline validation error (for example after a live TOML save).
    /// Clears any stale initial `load_error` so the banner reflects the latest parse state.
    pub fn set_validation_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.load_error = None;
        self.validation_error = error;
        cx.notify();
    }

    /// Keeps the TOML text buffer synchronized after a GUI-mode write without re-emitting.
    pub fn sync_toml_text(
        &mut self,
        toml_text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.syncing = true;
        self.toml_editor.update(cx, |editor, cx| {
            editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
            editor.set_value(toml_text, window, cx);
        });
        self.syncing = false;
    }

    fn sync_inputs_from_state(
        &mut self,
        raw_toml: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.syncing = true;
        let name = self.config.workspace.name.clone().unwrap_or_default();
        self.name_input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
        });
        self.add_member_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.toml_editor.update(cx, |editor, cx| {
            editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
            editor.set_value(raw_toml.to_string(), window, cx);
        });
        self.syncing = false;
    }

    fn set_mode(&mut self, next: ConfigEditorMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == next {
            return;
        }
        self.mode = next;
        let Some(path) = self.config_path.clone() else {
            cx.notify();
            return;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            cx.notify();
            return;
        };
        match next {
            ConfigEditorMode::Gui => {
                match WorkspaceConfig::from_toml_str(&raw, &path) {
                    Ok(cfg) => {
                        self.config = cfg;
                        self.load_error = None;
                        self.validation_error = None;
                    }
                    Err(err) => {
                        self.load_error = Some(err.to_string());
                        self.validation_error = None;
                    }
                }
                self.sync_inputs_from_state(&raw, window, cx);
            }
            ConfigEditorMode::Toml => {
                self.sync_toml_text(raw, window, cx);
            }
        }
        cx.notify();
    }

    fn on_name_input_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.syncing || !matches!(event, InputEvent::Change) {
            return;
        }
        let raw = state.read(cx).value().to_string();
        let trimmed = raw.trim();
        let next_name = (!trimmed.is_empty()).then(|| trimmed.to_string());
        if self.config.workspace.name == next_name {
            return;
        }
        self.config.workspace.name = next_name;
        self.validation_error = None;
        self.emit_changed(cx);
    }

    fn on_add_member_input_event(
        &mut self,
        _state: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.syncing {
            return;
        }
        if matches!(event, InputEvent::PressEnter { .. }) {
            self.add_member_from_input(window, cx);
        }
    }

    fn on_toml_editor_event(
        &mut self,
        state: &Entity<EditorState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.syncing || !matches!(event, InputEvent::Change) {
            return;
        }
        let (Some(workspace_ix), Some(config_path)) = (self.workspace_ix, self.config_path.clone())
        else {
            return;
        };
        let content = state.read(cx).value().to_string();
        cx.emit(WorkspaceConfigEditorEvent::TomlChanged {
            workspace_ix,
            config_path,
            content,
        });
    }

    fn add_member_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.add_member_input.read(cx).value().to_string();
        self.add_member_path_str(&raw, window, cx);
    }

    fn add_member_path_str(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root_dir) = self.root_dir.as_deref() else {
            return;
        };
        let member_path =
            match normalize_and_validate_member(root_dir, raw, &self.config.workspace.members) {
                Ok(path) => path,
                Err(err) => {
                    self.validation_error = Some(err);
                    cx.notify();
                    return;
                }
            };

        self.config.workspace.members.push(member_path);
        self.validation_error = None;
        self.syncing = true;
        self.add_member_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.syncing = false;
        self.emit_changed(cx);
        cx.notify();
    }

    fn remove_member_at(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.config.workspace.members.len() <= 1 || index >= self.config.workspace.members.len()
        {
            return;
        }
        self.config.workspace.members.remove(index);
        self.validation_error = None;
        self.emit_changed(cx);
        cx.notify();
    }

    fn browse_for_member(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(picked) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |editor, window, cx| {
                let raw = picked.display().to_string();
                editor.add_member_path_str(&raw, window, cx);
            });
        })
        .detach();
    }

    fn emit_changed(&self, cx: &mut Context<Self>) {
        let (Some(workspace_ix), Some(config_path)) = (self.workspace_ix, self.config_path.clone())
        else {
            return;
        };
        cx.emit(WorkspaceConfigEditorEvent::Changed {
            workspace_ix,
            config_path,
            config: self.config.clone(),
        });
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_ix = match self.mode {
            ConfigEditorMode::Gui => 0,
            ConfigEditorMode::Toml => 1,
        };
        let short_path = self
            .config_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "polyglot.toml".to_string());

        h_flex()
            .w_full()
            .px_4()
            .py_2p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        Icon::new(IconName::Boxes)
                            .size_4()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::WS_CONFIG_EDITOR_TITLE)),
                    )
                    .child(Tag::secondary().small().outline().child(short_path)),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        TabBar::new("ws-config-mode-tabs")
                            .segmented()
                            .xsmall()
                            .selected_index(selected_ix)
                            .child(
                                Tab::new()
                                    .accessibility_id("workspace-config.mode.gui")
                                    .aria_label(t(keys::CONFIG_MODE_GUI))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_CONFIG_MODE_GUI)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .label(t(keys::CONFIG_MODE_GUI)),
                            )
                            .child(
                                Tab::new()
                                    .accessibility_id("workspace-config.mode.toml")
                                    .aria_label(t(keys::CONFIG_MODE_TOML))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_CONFIG_MODE_TOML)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .label(t(keys::CONFIG_MODE_TOML)),
                            )
                            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                let next = if *ix == 0 {
                                    ConfigEditorMode::Gui
                                } else {
                                    ConfigEditorMode::Toml
                                };
                                this.set_mode(next, window, cx);
                            })),
                    )
                    .child(with_tooltip(
                        "ws-config-close-tip",
                        t(keys::TOOLTIP_WS_CONFIG_CLOSE),
                        Button::new("ws-config-close-btn")
                            .accessibility_id("workspace-config.close")
                            .accessibility_label(t(keys::WS_CONFIG_CLOSE_BTN))
                            .xsmall()
                            .ghost()
                            .icon(IconName::X)
                            .disabled(self.load_error.is_some() || self.validation_error.is_some())
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(WorkspaceConfigEditorEvent::Close);
                            })),
                    )),
            )
    }

    fn render_error_banner(
        &self,
        message: &str,
        show_toml_btn: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .w_full()
            .px_3()
            .py_2()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().danger.opacity(0.45))
            .bg(cx.theme().danger.opacity(0.10))
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size_4()
                            .text_color(cx.theme().danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().danger)
                            .child(message.to_string()),
                    ),
            )
            .when(show_toml_btn, |row| {
                row.child(with_tooltip(
                    "ws-config-switch-toml-tip",
                    t(keys::TOOLTIP_CONFIG_MODE_TOML),
                    Button::new("ws-config-switch-toml-btn")
                        .accessibility_id("workspace-config.switch-toml")
                        .accessibility_label(t(keys::CONFIG_MODE_TOML))
                        .xsmall()
                        .outline()
                        .label(t(keys::CONFIG_MODE_TOML))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_mode(ConfigEditorMode::Toml, window, cx);
                        })),
                ))
            })
    }

    fn render_member_row(
        &self,
        ix: usize,
        member: &Path,
        can_remove: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let member_text = member.display().to_string();
        let remove_tip = if can_remove {
            t(keys::TOOLTIP_WS_CONFIG_REMOVE_MEMBER)
        } else {
            t(keys::TOOLTIP_WS_CONFIG_REMOVE_MEMBER_LAST)
        };
        h_flex()
            .w_full()
            .px_3()
            .py_2()
            .items_center()
            .justify_between()
            .gap_2()
            .when(ix > 0, |row| {
                row.border_t_1().border_color(cx.theme().border)
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(IconName::Folder)
                            .size_3p5()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(SharedString::from(member_text)),
                    ),
            )
            .child(with_tooltip(
                SharedString::from(format!("ws-config-member-remove-tip-{ix}")),
                remove_tip.clone(),
                Button::new(SharedString::from(format!("ws-config-member-remove-{ix}")))
                    .accessibility_id(format!("workspace-config.member.{ix}.remove"))
                    .accessibility_label(remove_tip)
                    .xsmall()
                    .ghost()
                    .icon(IconName::Trash)
                    .disabled(!can_remove)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.remove_member_at(ix, cx);
                    })),
            ))
    }

    fn render_gui_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let can_remove = self.config.workspace.members.len() > 1;
        let member_rows: Vec<AnyElement> = self
            .config
            .workspace
            .members
            .iter()
            .enumerate()
            .map(|(ix, m)| {
                self.render_member_row(ix, m, can_remove, cx)
                    .into_any_element()
            })
            .collect();

        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .px_6()
            .py_5()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(680.))
                    .gap_5()
                    .when_some(self.load_error.as_deref(), |col, err| {
                        let msg = format!("{}\n{err}", t(keys::WS_CONFIG_ERR_PARSE_BANNER));
                        col.child(self.render_error_banner(&msg, true, cx))
                    })
                    .when(self.load_error.is_none(), |col| {
                        col.when_some(self.validation_error.as_deref(), |col, err| {
                            col.child(self.render_error_banner(err, false, cx))
                        })
                    })
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::WS_CONFIG_FIELD_NAME)),
                            )
                            .child(
                                div()
                                    .id("ws-config-name-wrap")
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_WS_CONFIG_NAME)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .child(
                                        Input::new(&self.name_input)
                                            .accessibility_id("workspace-config.name")
                                            .aria_label(t(keys::WS_CONFIG_FIELD_NAME))
                                            .small(),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_2p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(t(keys::WS_CONFIG_SECTION_MEMBERS)),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .px_3()
                                    .py_2()
                                    .gap_2()
                                    .items_start()
                                    .rounded(cx.theme().radius)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .bg(cx.theme().secondary.opacity(0.35))
                                    .child(
                                        Icon::new(IconName::Info)
                                            .size_3p5()
                                            .mt(px(2.))
                                            .text_color(cx.theme().muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(t(keys::WS_CONFIG_REMOVE_NOTE)),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .rounded(cx.theme().radius)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .overflow_hidden()
                                    .children(member_rows),
                            )
                            .child(self.render_add_member_row(cx)),
                    ),
            )
    }

    fn render_add_member_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("ws-config-add-member-wrap")
                    .flex_1()
                    .min_w_0()
                    .tooltip(text_tooltip(t(keys::TOOLTIP_WS_CONFIG_ADD_MEMBER_INPUT)))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Input::new(&self.add_member_input)
                            .accessibility_id("workspace-config.add-member.input")
                            .aria_label(t(keys::TOOLTIP_WS_CONFIG_ADD_MEMBER_INPUT))
                            .small(),
                    ),
            )
            .child(with_tooltip(
                "ws-config-browse-member-tip",
                t(keys::TOOLTIP_WS_CONFIG_ADD_MEMBER_BROWSE),
                Button::new("ws-config-browse-member-btn")
                    .accessibility_id("workspace-config.add-member.browse")
                    .accessibility_label(t(keys::WS_CONFIG_BROWSE_MEMBER_BTN))
                    .small()
                    .outline()
                    .icon(IconName::FolderOpen)
                    .label(t(keys::WS_CONFIG_BROWSE_MEMBER_BTN))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browse_for_member(window, cx);
                    })),
            ))
            .child(with_tooltip(
                "ws-config-add-member-submit-tip",
                t(keys::TOOLTIP_WS_CONFIG_ADD_MEMBER_SUBMIT),
                Button::new("ws-config-add-member-submit-btn")
                    .accessibility_id("workspace-config.add-member.submit")
                    .accessibility_label(t(keys::WS_CONFIG_ADD_MEMBER_BTN))
                    .small()
                    .primary()
                    .icon(IconName::Plus)
                    .label(t(keys::WS_CONFIG_ADD_MEMBER_BTN))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.add_member_from_input(window, cx);
                    })),
            ))
    }

    fn render_toml_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .when_some(
                self.validation_error
                    .as_deref()
                    .or(self.load_error.as_deref()),
                |col, err| {
                    col.child(
                        div()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(self.render_error_banner(err, false, cx)),
                    )
                },
            )
            .child(
                div()
                    .id("ws-config-toml-wrap")
                    .accessibility_id("workspace-config.toml")
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(&self.toml_editor)
                            .aria_label(t(keys::TOOLTIP_CONFIG_MODE_TOML))
                            .bordered(false)
                            .size_full(),
                    ),
            )
    }
}

impl Render for WorkspaceConfigEditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(self.render_header(cx))
            .child(match self.mode {
                ConfigEditorMode::Gui => self.render_gui_body(cx).into_any_element(),
                ConfigEditorMode::Toml => self.render_toml_body(cx).into_any_element(),
            })
    }
}

/// Normalizes a candidate member path relative to `workspace_root`, validates that it points to a
/// real non-nested Polyglot project and rejects duplicates.
pub(crate) fn normalize_and_validate_member(
    workspace_root: &Path,
    raw_input: &str,
    existing_members: &[PathBuf],
) -> Result<PathBuf, String> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Err(t(keys::WS_CONFIG_ERR_EMPTY_PATH));
    }

    let raw_path = PathBuf::from(trimmed);
    let candidate_abs = if raw_path.is_absolute() {
        raw_path
    } else {
        workspace_root.join(raw_path)
    };
    let candidate_dir = if candidate_abs
        .file_name()
        .is_some_and(|n| n == "polyglot.toml")
    {
        candidate_abs
            .parent()
            .unwrap_or(&candidate_abs)
            .to_path_buf()
    } else {
        candidate_abs
    };

    // Validate that the target is a loadable non-nested Polyglot project.
    match PolyglotManifest::load(&candidate_dir) {
        Ok(PolyglotManifest::Project(_)) => {}
        Ok(PolyglotManifest::Workspace(_)) => {
            return Err(format!(
                "{} is a workspace; nested workspaces are not supported",
                candidate_dir.display()
            ));
        }
        Err(err) => return Err(err.to_string()),
    }

    let canon_ws = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let canon_candidate = candidate_dir
        .canonicalize()
        .unwrap_or_else(|_| candidate_dir.clone());

    for existing in existing_members {
        let existing_abs = if existing.is_absolute() {
            existing.clone()
        } else {
            workspace_root.join(existing)
        };
        let existing_dir = if existing_abs
            .file_name()
            .is_some_and(|n| n == "polyglot.toml")
        {
            existing_abs.parent().unwrap_or(&existing_abs).to_path_buf()
        } else {
            existing_abs
        };
        let canon_existing = existing_dir.canonicalize().unwrap_or(existing_dir);
        if canon_existing == canon_candidate {
            return Err(t(keys::WS_CONFIG_ERR_DUPLICATE));
        }
    }

    let stored_path = canon_candidate
        .strip_prefix(&canon_ws)
        .map(Path::to_path_buf)
        .unwrap_or(candidate_dir);
    Ok(stored_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_model::{OpenPathResult, WorkspaceModel};

    #[test]
    fn normalize_and_reload_workspace_members_preserves_files_on_disk() {
        let base = std::env::temp_dir().join(format!(
            "polyglot-ws-cfg-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ws_root = base.join("ws");
        let app_dir = ws_root.join("app");
        let web_dir = ws_root.join("web");
        std::fs::create_dir_all(app_dir.join("locales/en")).unwrap();
        std::fs::create_dir_all(web_dir.join("locales/en")).unwrap();
        std::fs::write(app_dir.join("locales/en/app.mf2"), "hello = Hello\n").unwrap();
        std::fs::write(web_dir.join("locales/en/web.mf2"), "hi = Hi\n").unwrap();
        std::fs::write(
            app_dir.join("polyglot.toml"),
            "[project]\nname = \"App\"\nsource_format = \"icu_v2\"\nsource_dir = \"locales\"\nsource_locale = \"en\"\nlocales = [\"en\"]\n",
        )
        .unwrap();
        std::fs::write(
            web_dir.join("polyglot.toml"),
            "[project]\nname = \"Web\"\nsource_format = \"icu_v2\"\nsource_dir = \"locales\"\nsource_locale = \"en\"\nlocales = [\"en\"]\n",
        )
        .unwrap();
        let ws_toml = ws_root.join("polyglot.toml");
        std::fs::write(
            &ws_toml,
            "version = 1\n\n[workspace]\nname = \"Suite\"\nmembers = [\"app\"]\n",
        )
        .unwrap();

        // Rejects duplicate and normalizes absolute member path to relative.
        let existing = vec![PathBuf::from("app")];
        assert!(normalize_and_validate_member(&ws_root, "app", &existing).is_err());
        let added =
            normalize_and_validate_member(&ws_root, &web_dir.display().to_string(), &existing)
                .unwrap();
        assert_eq!(added, PathBuf::from("web"));

        // Open workspace, add web member, reload, then remove web member and verify files remain.
        let mut model = WorkspaceModel::default();
        let OpenPathResult::Workspace { workspace_ix, .. } = model.open_path(&ws_toml).unwrap()
        else {
            panic!("expected workspace");
        };
        assert_eq!(
            model.workspace_member_project_indices(workspace_ix).len(),
            1
        );

        let cfg = WorkspaceConfig {
            version: 1,
            workspace: WorkspaceTable {
                name: Some("Suite Renamed".to_string()),
                glossaries_dir: None,
                members: vec![PathBuf::from("app"), PathBuf::from("web")],
            },
        };
        std::fs::write(&ws_toml, cfg.to_toml_string().unwrap()).unwrap();
        let new_indices = model.reload_workspace(workspace_ix).unwrap();
        assert_eq!(new_indices.len(), 1);
        assert_eq!(model.workspaces[workspace_ix].name, "Suite Renamed");
        assert_eq!(
            model.workspace_member_project_indices(workspace_ix).len(),
            2
        );

        // Remove web member from workspace; its files on disk must remain untouched.
        let cfg_removed = WorkspaceConfig {
            version: 1,
            workspace: WorkspaceTable {
                name: Some("Suite Renamed".to_string()),
                glossaries_dir: None,
                members: vec![PathBuf::from("app")],
            },
        };
        std::fs::write(&ws_toml, cfg_removed.to_toml_string().unwrap()).unwrap();
        let added_after_remove = model.reload_workspace(workspace_ix).unwrap();
        assert!(added_after_remove.is_empty());
        assert_eq!(
            model.workspace_member_project_indices(workspace_ix).len(),
            1
        );
        assert!(web_dir.join("polyglot.toml").is_file());
        assert!(web_dir.join("locales/en/web.mf2").is_file());

        let _ = std::fs::remove_dir_all(&base);
    }
}
