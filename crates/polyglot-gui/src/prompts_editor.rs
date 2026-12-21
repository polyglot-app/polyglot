//! Dual-mode (Visual form + Raw Markdown) center-pane editor for global AI prompts.

use crate::ai::prompts_store::{
    CustomSystemPrompt, QUICK_PROMPTS_FILE, QuickPromptItem, SYSTEM_PROMPT_FILE, SystemPromptMode,
    effective_quick_prompts, load_quick_prompts_from, load_quick_prompts_raw_from,
    load_system_prompt_from, load_system_prompt_raw_from, parse_quick_prompts_markdown,
    parse_system_prompt_markdown, save_prompt_markdown_to, serialize_quick_prompts_markdown,
    serialize_system_prompt_markdown,
};
use crate::highlighter::{PolyglotLanguage, polyglot_highlighter_factory};
use crate::i18n::{keys, t};
use crate::with_tooltip;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Editor, EditorState, Input, InputEvent, InputState, Textarea, TextareaState,
};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ListAlignment, ListState, ParentElement as _, Render, StatefulInteractiveElement,
    Styled as _, Subscription, Window, div, list, px,
};
use std::path::{Path, PathBuf};

/// Which global prompt file is active inside [`PromptsEditorView`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PromptsEditorTab {
    /// Global system prompt instructions (`prompts/system.md`).
    #[default]
    System,
    /// Global quick prompt buttons (`prompts/quick-prompts.md`).
    QuickPrompts,
}

impl PromptsEditorTab {
    /// Returns the relative file label shown in the editor header.
    pub fn file_label(self) -> &'static str {
        match self {
            Self::System => "prompts/system.md",
            Self::QuickPrompts => "prompts/quick-prompts.md",
        }
    }

    /// Returns the file name used for Import/Export notifications and dialogs.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::System => SYSTEM_PROMPT_FILE,
            Self::QuickPrompts => QUICK_PROMPTS_FILE,
        }
    }
}

/// Visual vs. raw Markdown editing mode inside [`PromptsEditorView`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PromptsEditorMode {
    /// Structured form view for system prompt settings and quick prompt cards.
    #[default]
    Visual,
    /// Direct syntax-highlighted Markdown editor backed by the file on disk.
    Markdown,
}

/// Events emitted by [`PromptsEditorView`] back to `PolyglotStudio`.
#[derive(Debug, Clone)]
pub enum PromptsEditorEvent {
    /// Prompt contents changed and were saved to disk; host should reload active prompts.
    Changed,
    /// User clicked Import for the given tab.
    RequestImport(PromptsEditorTab),
    /// User clicked Export for the given tab.
    RequestExport(PromptsEditorTab),
    /// User clicked Reset to Defaults for the given tab.
    RequestReset(PromptsEditorTab),
    /// User clicked Close to return to the previous center document.
    Close,
}

struct QuickPromptRowState {
    id: u64,
    label_input: Entity<InputState>,
    body_input: Entity<TextareaState>,
    _subs: Vec<Subscription>,
}

/// Center-pane editor for customizing global AI system prompts and quick prompts.
pub struct PromptsEditorView {
    active_tab: PromptsEditorTab,
    mode: PromptsEditorMode,
    system_path: PathBuf,
    quick_path: PathBuf,
    system_mode: SystemPromptMode,
    system_input: Entity<TextareaState>,
    show_preview: bool,
    effective_preview: String,
    quick_rows: Vec<QuickPromptRowState>,
    next_row_id: u64,
    quick_list_state: ListState,
    markdown_editor: Entity<EditorState>,
    suppress_sync: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PromptsEditorEvent> for PromptsEditorView {}

impl PromptsEditorView {
    /// Creates a new [`PromptsEditorView`] bound to `system_path` and `quick_path`.
    pub fn new(
        system_path: PathBuf,
        quick_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let system_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(t(keys::PROMPTS_SYSTEM_INSTRUCTIONS_PLACEHOLDER))
                .rows(10)
        });
        let markdown_editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx);
            state.set_highlighter_factory(polyglot_highlighter_factory(), cx);
            state.set_highlighter(PolyglotLanguage::Markdown.as_str(), cx);
            state
        });
        let system_sub = cx.subscribe_in(&system_input, window, Self::on_system_input_event);
        let md_sub = cx.subscribe_in(&markdown_editor, window, Self::on_markdown_editor_event);

        Self {
            active_tab: PromptsEditorTab::System,
            mode: PromptsEditorMode::Visual,
            system_path,
            quick_path,
            system_mode: SystemPromptMode::Append,
            system_input,
            show_preview: false,
            effective_preview: String::new(),
            quick_rows: Vec::new(),
            next_row_id: 1,
            quick_list_state: ListState::new(0, ListAlignment::Top, px(200.)),
            markdown_editor,
            suppress_sync: false,
            _subscriptions: vec![system_sub, md_sub],
        }
    }

    /// Returns the currently active tab.
    pub fn active_tab(&self) -> PromptsEditorTab {
        self.active_tab
    }

    /// Returns the currently active editing mode.
    pub fn mode(&self) -> PromptsEditorMode {
        self.mode
    }

    /// Returns the current system prompt application mode (`Append` or `Replace`).
    pub fn system_mode(&self) -> SystemPromptMode {
        self.system_mode
    }

    /// Returns whether the effective system prompt preview is expanded.
    pub fn is_preview_visible(&self) -> bool {
        self.show_preview
    }

    /// Returns the number of quick prompt rows currently loaded in Visual mode.
    pub fn quick_prompt_count(&self) -> usize {
        self.quick_rows.len()
    }

    /// Returns the on-disk path for `prompts/system.md`.
    pub fn system_path(&self) -> &Path {
        &self.system_path
    }

    /// Returns the on-disk path for `prompts/quick-prompts.md`.
    pub fn quick_path(&self) -> &Path {
        &self.quick_path
    }

    /// Updates the read-only assembled system prompt preview shown in Visual mode.
    pub fn set_effective_preview(&mut self, preview: String, cx: &mut Context<Self>) {
        self.effective_preview = preview;
        cx.notify();
    }

    /// Reloads both `system.md` and `quick-prompts.md` from disk and syncs all controls.
    pub fn reload_from_disk(
        &mut self,
        effective_preview: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.effective_preview = effective_preview;
        let parsed_system = load_system_prompt_from(&self.system_path);
        let quick_items =
            effective_quick_prompts(load_quick_prompts_from(&self.quick_path).as_deref());

        self.suppress_sync = true;
        self.system_mode = parsed_system.mode;
        self.system_input.update(cx, |state, cx| {
            state.set_value(parsed_system.instructions.clone(), window, cx);
        });
        self.rebuild_quick_rows(&quick_items, window, cx);
        self.load_markdown_editor_from_disk(window, cx);
        self.suppress_sync = false;
        cx.notify();
    }

    /// Switches between the System Prompt and Quick Prompts tabs.
    pub fn set_active_tab(
        &mut self,
        tab: PromptsEditorTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        self.suppress_sync = true;
        self.load_markdown_editor_from_disk(window, cx);
        self.suppress_sync = false;
        cx.notify();
    }

    /// Switches between Visual form mode and raw Markdown mode.
    pub fn set_mode(
        &mut self,
        mode: PromptsEditorMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.suppress_sync = true;
        match mode {
            PromptsEditorMode::Markdown => {
                self.load_markdown_editor_from_disk(window, cx);
            }
            PromptsEditorMode::Visual => {
                self.sync_visual_from_disk(window, cx);
            }
        }
        self.suppress_sync = false;
        cx.notify();
    }

    /// Sets the system prompt mode (`Append` or `Replace`) and persists `system.md`.
    pub fn set_system_mode(
        &mut self,
        mode: SystemPromptMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.system_mode == mode {
            return;
        }
        self.system_mode = mode;
        self.persist_system_from_visual(window, cx);
        cx.notify();
    }

    /// Toggles visibility of the live assembled system prompt preview.
    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.show_preview = !self.show_preview;
        cx.notify();
    }

    /// Appends a new blank quick prompt card and persists `quick-prompts.md`.
    pub fn add_quick_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = self.current_quick_prompts(cx);
        items.push(QuickPromptItem {
            label: String::new(),
            prompt: String::new(),
        });
        self.suppress_sync = true;
        self.rebuild_quick_rows(&items, window, cx);
        self.suppress_sync = false;
        self.persist_quick_from_visual(window, cx);
        cx.notify();
    }

    /// Moves the quick prompt at `ix` up (`delta = -1`) or down (`delta = 1`).
    pub fn move_quick_prompt(
        &mut self,
        ix: usize,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = ix as isize + delta;
        if target < 0 || (target as usize) >= self.quick_rows.len() {
            return;
        }
        self.quick_rows.swap(ix, target as usize);
        self.quick_list_state.reset(self.quick_rows.len());
        self.persist_quick_from_visual(window, cx);
        cx.notify();
    }

    /// Deletes the quick prompt card at `ix` and persists `quick-prompts.md`.
    pub fn delete_quick_prompt(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.quick_rows.len() {
            return;
        }
        self.quick_rows.remove(ix);
        self.quick_list_state.reset(self.quick_rows.len());
        self.persist_quick_from_visual(window, cx);
        cx.notify();
    }

    /// Returns the current [`CustomSystemPrompt`] reflected by the Visual controls.
    pub fn current_system_prompt(&self, cx: &App) -> CustomSystemPrompt {
        CustomSystemPrompt {
            mode: self.system_mode,
            instructions: self.system_input.read(cx).value().to_string(),
        }
    }

    /// Returns the current ordered quick prompts reflected by the Visual controls.
    pub fn current_quick_prompts(&self, cx: &App) -> Vec<QuickPromptItem> {
        self.quick_rows
            .iter()
            .map(|row| QuickPromptItem {
                label: row.label_input.read(cx).value().to_string(),
                prompt: row.body_input.read(cx).value().to_string(),
            })
            .collect()
    }

    /// Returns the current Markdown text for `tab` (for export or inspection).
    pub fn current_markdown_for_tab(&self, tab: PromptsEditorTab, cx: &App) -> String {
        if self.mode == PromptsEditorMode::Markdown && self.active_tab == tab {
            return self.markdown_editor.read(cx).value().to_string();
        }
        match tab {
            PromptsEditorTab::System => load_system_prompt_raw_from(&self.system_path),
            PromptsEditorTab::QuickPrompts => load_quick_prompts_raw_from(&self.quick_path),
        }
    }

    fn load_markdown_editor_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = match self.active_tab {
            PromptsEditorTab::System => load_system_prompt_raw_from(&self.system_path),
            PromptsEditorTab::QuickPrompts => load_quick_prompts_raw_from(&self.quick_path),
        };
        self.markdown_editor.update(cx, |state, cx| {
            state.set_value(raw, window, cx);
        });
    }

    fn sync_visual_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_tab {
            PromptsEditorTab::System => {
                let parsed = load_system_prompt_from(&self.system_path);
                self.system_mode = parsed.mode;
                self.system_input.update(cx, |state, cx| {
                    state.set_value(parsed.instructions, window, cx);
                });
            }
            PromptsEditorTab::QuickPrompts => {
                let items =
                    effective_quick_prompts(load_quick_prompts_from(&self.quick_path).as_deref());
                self.rebuild_quick_rows(&items, window, cx);
            }
        }
    }

    fn rebuild_quick_rows(
        &mut self,
        items: &[QuickPromptItem],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_rows.clear();
        for item in items {
            let id = self.next_row_id;
            self.next_row_id += 1;
            let label_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(t(keys::PROMPTS_QUICK_LABEL_PLACEHOLDER))
                    .default_value(item.label.clone())
            });
            let body_input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder(t(keys::PROMPTS_QUICK_BODY_PLACEHOLDER))
                    .default_value(item.prompt.clone())
                    .auto_grow(2, 6)
            });
            let label_sub = cx.subscribe_in(&label_input, window, Self::on_quick_input_event);
            let body_sub = cx.subscribe_in(&body_input, window, Self::on_quick_textarea_event);
            self.quick_rows.push(QuickPromptRowState {
                id,
                label_input,
                body_input,
                _subs: vec![label_sub, body_sub],
            });
        }
        self.quick_list_state.reset(self.quick_rows.len());
    }

    fn on_system_input_event(
        &mut self,
        _: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_sync || !matches!(event, InputEvent::Change) {
            return;
        }
        self.persist_system_from_visual(window, cx);
    }

    fn on_quick_input_event(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_sync || !matches!(event, InputEvent::Change) {
            return;
        }
        self.persist_quick_from_visual(window, cx);
    }

    fn on_quick_textarea_event(
        &mut self,
        _: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_sync || !matches!(event, InputEvent::Change) {
            return;
        }
        self.persist_quick_from_visual(window, cx);
    }

    fn on_markdown_editor_event(
        &mut self,
        _: &Entity<EditorState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_sync || !matches!(event, InputEvent::Change) {
            return;
        }
        let raw = self.markdown_editor.read(cx).value().to_string();
        let target_path = match self.active_tab {
            PromptsEditorTab::System => &self.system_path,
            PromptsEditorTab::QuickPrompts => &self.quick_path,
        };
        if let Err(err) = save_prompt_markdown_to(target_path, &raw) {
            tracing::warn!(error = %err, path = %target_path.display(), "failed to save prompt markdown");
            return;
        }
        self.suppress_sync = true;
        match self.active_tab {
            PromptsEditorTab::System => {
                let parsed = parse_system_prompt_markdown(&raw);
                self.system_mode = parsed.mode;
                self.system_input.update(cx, |state, cx| {
                    state.set_value(parsed.instructions, window, cx);
                });
            }
            PromptsEditorTab::QuickPrompts => {
                let parsed = parse_quick_prompts_markdown(&raw);
                self.rebuild_quick_rows(&parsed, window, cx);
            }
        }
        self.suppress_sync = false;
        cx.emit(PromptsEditorEvent::Changed);
    }

    fn persist_system_from_visual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.current_system_prompt(cx);
        let markdown = serialize_system_prompt_markdown(&prompt);
        if let Err(err) = save_prompt_markdown_to(&self.system_path, &markdown) {
            tracing::warn!(error = %err, path = %self.system_path.display(), "failed to save system.md");
            return;
        }
        if self.active_tab == PromptsEditorTab::System {
            self.suppress_sync = true;
            self.markdown_editor.update(cx, |state, cx| {
                state.set_value(markdown, window, cx);
            });
            self.suppress_sync = false;
        }
        cx.emit(PromptsEditorEvent::Changed);
    }

    fn persist_quick_from_visual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.current_quick_prompts(cx);
        let markdown = serialize_quick_prompts_markdown(&items);
        if let Err(err) = save_prompt_markdown_to(&self.quick_path, &markdown) {
            tracing::warn!(error = %err, path = %self.quick_path.display(), "failed to save quick-prompts.md");
            return;
        }
        if self.active_tab == PromptsEditorTab::QuickPrompts {
            self.suppress_sync = true;
            self.markdown_editor.update(cx, |state, cx| {
                state.set_value(markdown, window, cx);
            });
            self.suppress_sync = false;
        }
        cx.emit(PromptsEditorEvent::Changed);
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab = self.active_tab;
        let tab_ix = match active_tab {
            PromptsEditorTab::System => 0,
            PromptsEditorTab::QuickPrompts => 1,
        };
        let mode_ix = match self.mode {
            PromptsEditorMode::Visual => 0,
            PromptsEditorMode::Markdown => 1,
        };

        h_flex()
            .h(px(36.))
            .px_2p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().tab_bar)
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        Icon::new(IconName::Bot)
                            .size_3p5()
                            .flex_shrink_0()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::PROMPTS_EDITOR_TITLE)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(active_tab.file_label()),
                    )
                    .child(
                        TabBar::new("prompts-file-tabs")
                            .segmented()
                            .xsmall()
                            .selected_index(tab_ix)
                            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                let tab = if *ix == 1 {
                                    PromptsEditorTab::QuickPrompts
                                } else {
                                    PromptsEditorTab::System
                                };
                                this.set_active_tab(tab, window, cx);
                            }))
                            .child(
                                Tab::new()
                                    .accessibility_id("prompts.tab.system")
                                    .label(t(keys::PROMPTS_TAB_SYSTEM)),
                            )
                            .child(
                                Tab::new()
                                    .accessibility_id("prompts.tab.quick")
                                    .label(t(keys::PROMPTS_TAB_QUICK)),
                            ),
                    ),
            )
            .child(self.render_header_actions(mode_ix, active_tab, cx))
    }

    fn render_header_actions(
        &self,
        mode_ix: usize,
        active_tab: PromptsEditorTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .items_center()
            .gap_1p5()
            .flex_shrink_0()
            .child(
                TabBar::new("prompts-mode-tabs")
                    .segmented()
                    .xsmall()
                    .selected_index(mode_ix)
                    .on_click(cx.listener(|this, ix: &usize, window, cx| {
                        let mode = if *ix == 1 {
                            PromptsEditorMode::Markdown
                        } else {
                            PromptsEditorMode::Visual
                        };
                        this.set_mode(mode, window, cx);
                    }))
                    .child(
                        Tab::new()
                            .accessibility_id("prompts.mode.visual")
                            .label(t(keys::PROMPTS_MODE_VISUAL)),
                    )
                    .child(
                        Tab::new()
                            .accessibility_id("prompts.mode.markdown")
                            .label(t(keys::PROMPTS_MODE_MARKDOWN)),
                    ),
            )
            .child(with_tooltip(
                "prompts-import-tip",
                t(keys::TOOLTIP_PROMPTS_IMPORT),
                Button::new("prompts-import-btn")
                    .accessibility_id("prompts.import")
                    .accessibility_label(t(keys::PROMPTS_IMPORT_BTN))
                    .ghost()
                    .xsmall()
                    .label(t(keys::PROMPTS_IMPORT_BTN))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PromptsEditorEvent::RequestImport(active_tab));
                    })),
            ))
            .child(with_tooltip(
                "prompts-export-tip",
                t(keys::TOOLTIP_PROMPTS_EXPORT),
                Button::new("prompts-export-btn")
                    .accessibility_id("prompts.export")
                    .accessibility_label(t(keys::PROMPTS_EXPORT_BTN))
                    .ghost()
                    .xsmall()
                    .label(t(keys::PROMPTS_EXPORT_BTN))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PromptsEditorEvent::RequestExport(active_tab));
                    })),
            ))
            .child(with_tooltip(
                "prompts-reset-tip",
                t(keys::TOOLTIP_PROMPTS_RESET),
                Button::new("prompts-reset-btn")
                    .accessibility_id("prompts.reset")
                    .accessibility_label(t(keys::PROMPTS_RESET_BTN))
                    .ghost()
                    .xsmall()
                    .label(t(keys::PROMPTS_RESET_BTN))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PromptsEditorEvent::RequestReset(active_tab));
                    })),
            ))
            .child(with_tooltip(
                "prompts-close-tip",
                t(keys::TOOLTIP_PROMPTS_CLOSE),
                Button::new("prompts-close-btn")
                    .accessibility_id("prompts.close")
                    .accessibility_label(t(keys::TOOLTIP_PROMPTS_CLOSE))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(PromptsEditorEvent::Close);
                    })),
            ))
    }

    fn render_system_visual(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode_ix = match self.system_mode {
            SystemPromptMode::Append => 0,
            SystemPromptMode::Replace => 1,
        };
        let mode_hint = match self.system_mode {
            SystemPromptMode::Append => t(keys::PROMPTS_SYSTEM_MODE_APPEND_HINT),
            SystemPromptMode::Replace => t(keys::PROMPTS_SYSTEM_MODE_REPLACE_HINT),
        };
        let is_replace = self.system_mode == SystemPromptMode::Replace;
        let preview_label = if self.show_preview {
            t(keys::PROMPTS_SYSTEM_PREVIEW_HIDE)
        } else {
            t(keys::PROMPTS_SYSTEM_PREVIEW_SHOW)
        };

        v_flex()
            .id("prompts-system-visual-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_4()
            .gap_4()
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::PROMPTS_SYSTEM_MODE_LABEL)),
                    )
                    .child(
                        TabBar::new("prompts-system-mode-tabs")
                            .segmented()
                            .small()
                            .selected_index(mode_ix)
                            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                let mode = if *ix == 1 {
                                    SystemPromptMode::Replace
                                } else {
                                    SystemPromptMode::Append
                                };
                                this.set_system_mode(mode, window, cx);
                            }))
                            .child(
                                Tab::new()
                                    .accessibility_id("prompts.system.mode.append")
                                    .label(t(keys::PROMPTS_SYSTEM_MODE_APPEND)),
                            )
                            .child(
                                Tab::new()
                                    .accessibility_id("prompts.system.mode.replace")
                                    .label(t(keys::PROMPTS_SYSTEM_MODE_REPLACE)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if is_replace {
                                cx.theme().warning_foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .when(is_replace, |d| {
                                d.px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .bg(cx.theme().warning.opacity(0.12))
                                    .border_1()
                                    .border_color(cx.theme().warning.opacity(0.4))
                            })
                            .child(mode_hint),
                    ),
            )
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::PROMPTS_SYSTEM_INSTRUCTIONS_LABEL)),
                    )
                    .child(
                        Textarea::new(&self.system_input)
                            .accessibility_id("prompts.system.instructions")
                            .aria_label(t(keys::PROMPTS_SYSTEM_INSTRUCTIONS_LABEL))
                            .h(px(260.)),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(with_tooltip(
                        "prompts-preview-tip",
                        t(keys::TOOLTIP_PROMPTS_SYSTEM_PREVIEW),
                        Button::new("prompts-preview-toggle")
                            .accessibility_id("prompts.system.preview-toggle")
                            .accessibility_label(preview_label.clone())
                            .outline()
                            .xsmall()
                            .icon(if self.show_preview {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .label(preview_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_preview(cx);
                            })),
                    ))
                    .when(self.show_preview, |container| {
                        container.child(
                            div()
                                .p_3()
                                .rounded_md()
                                .bg(cx.theme().secondary.opacity(0.45))
                                .border_1()
                                .border_color(cx.theme().border)
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(cx.theme().foreground)
                                .child(self.effective_preview.clone()),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_quick_visual(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.quick_rows.len();
        let view = cx.entity().clone();

        v_flex()
            .flex_1()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::PROMPTS_TAB_QUICK)),
                    )
                    .child(with_tooltip(
                        "prompts-quick-add-tip",
                        t(keys::TOOLTIP_PROMPTS_QUICK_ADD),
                        Button::new("prompts-quick-add-btn")
                            .accessibility_id("prompts.quick.add")
                            .accessibility_label(t(keys::PROMPTS_QUICK_ADD_BTN))
                            .primary()
                            .xsmall()
                            .icon(IconName::Plus)
                            .label(t(keys::PROMPTS_QUICK_ADD_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_quick_prompt(window, cx);
                            })),
                    )),
            )
            .child(if count == 0 {
                div()
                    .p_4()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.35))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::PROMPTS_QUICK_EMPTY))
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        list(self.quick_list_state.clone(), move |ix, _window, cx| {
                            view.update(cx, |this, cx| this.render_quick_prompt_row(ix, cx))
                        })
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.quick_list_state)
                    .into_any_element()
            })
            .into_any_element()
    }

    fn render_quick_prompt_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.quick_rows.get(ix) else {
            return div().into_any_element();
        };
        let total = self.quick_rows.len();
        let row_id = row.id;

        div()
            .pb_2p5()
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.25))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&row.label_input)
                                        .accessibility_id(format!("prompts.quick.{ix}.label"))
                                        .aria_label(t(keys::PROMPTS_QUICK_LABEL_PLACEHOLDER))
                                        .small(),
                                ),
                            )
                            .child(with_tooltip(
                                ("prompts-quick-up-tip", row_id),
                                t(keys::TOOLTIP_PROMPTS_QUICK_UP),
                                Button::new(("prompts-quick-up", row_id))
                                    .accessibility_id(format!("prompts.quick.{ix}.up"))
                                    .accessibility_label(t(keys::TOOLTIP_PROMPTS_QUICK_UP))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowUp)
                                    .disabled(ix == 0)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.move_quick_prompt(ix, -1, window, cx);
                                    })),
                            ))
                            .child(with_tooltip(
                                ("prompts-quick-down-tip", row_id),
                                t(keys::TOOLTIP_PROMPTS_QUICK_DOWN),
                                Button::new(("prompts-quick-down", row_id))
                                    .accessibility_id(format!("prompts.quick.{ix}.down"))
                                    .accessibility_label(t(keys::TOOLTIP_PROMPTS_QUICK_DOWN))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowDown)
                                    .disabled(ix + 1 >= total)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.move_quick_prompt(ix, 1, window, cx);
                                    })),
                            ))
                            .child(with_tooltip(
                                ("prompts-quick-delete-tip", row_id),
                                t(keys::TOOLTIP_PROMPTS_QUICK_DELETE),
                                Button::new(("prompts-quick-delete", row_id))
                                    .accessibility_id(format!("prompts.quick.{ix}.delete"))
                                    .accessibility_label(t(keys::TOOLTIP_PROMPTS_QUICK_DELETE))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Delete)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.delete_quick_prompt(ix, window, cx);
                                    })),
                            )),
                    )
                    .child(
                        Textarea::new(&row.body_input)
                            .accessibility_id(format!("prompts.quick.{ix}.body"))
                            .aria_label(t(keys::PROMPTS_QUICK_BODY_PLACEHOLDER)),
                    ),
            )
            .into_any_element()
    }

    fn render_markdown(&self) -> AnyElement {
        div()
            .id("prompts-markdown-editor-wrap")
            .accessibility_id("prompts.markdown.editor")
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                Editor::new(&self.markdown_editor)
                    .aria_label(t(keys::PROMPTS_MODE_MARKDOWN))
                    .size_full()
                    .bordered(false)
                    .rounded(px(0.)),
            )
            .into_any_element()
    }
}

impl Render for PromptsEditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.mode {
            PromptsEditorMode::Visual => match self.active_tab {
                PromptsEditorTab::System => self.render_system_visual(cx),
                PromptsEditorTab::QuickPrompts => self.render_quick_visual(cx),
            },
            PromptsEditorMode::Markdown => self.render_markdown(),
        };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(self.render_header(cx))
            .child(body)
    }
}
