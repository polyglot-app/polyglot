//! Centered modal dialog displaying a unified line diff between a historical revision
//! and the current version of a document, message or comment.

use crate::i18n::{keys, t};
use crate::with_tooltip;
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton, MouseDownEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, list, px,
};
use polyglot_lib::{
    DiffLine, DiffLineKind, HistoryItemKind, compute_line_diff, format_history_timestamp,
};
use std::path::PathBuf;

/// Target metadata and texts opened inside [`HistoryDiffModal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryDiffTarget {
    /// Optional owning project root when opened from a workspace history view.
    pub project_root: Option<PathBuf>,
    /// Locale tag (e.g. `"en"`).
    pub locale: String,
    /// Entry key or relative document path (e.g. `"docs/guide.md"`).
    pub entry_key: String,
    /// Optional message attribute name.
    pub attribute_name: Option<String>,
    /// History item kind.
    pub kind: HistoryItemKind,
    /// Hex-encoded Automerge `ChangeHash` of the historical commit.
    pub change_hash_hex: String,
    /// Commit timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Author label of the historical commit.
    pub author_label: String,
    /// `true` when the historical row was a deletion (revert restores prior version).
    pub restore_deleted_previous: bool,
    /// Historical content being inspected.
    pub historical_text: String,
    /// Current live content to compare against.
    pub current_text: String,
    /// Whether mutating actions (such as revert) are disabled.
    pub readonly: bool,
}

/// Events emitted by [`HistoryDiffModal`] to [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryDiffModalEvent {
    /// User dismissed the modal.
    Close,
    /// User clicked "Revert to this version" (or "Restore previous version") inside the diff modal.
    Revert(Box<HistoryDiffTarget>),
}

/// Centered unified diff modal comparing a historical revision against the current version.
pub struct HistoryDiffModal {
    target: Option<HistoryDiffTarget>,
    diff_lines: Vec<DiffLine>,
    added_count: usize,
    removed_count: usize,
    loading: bool,
    load_generation: u64,
    list_state: ListState,
    focus_handle: FocusHandle,
}

impl EventEmitter<HistoryDiffModalEvent> for HistoryDiffModal {}

impl Focusable for HistoryDiffModal {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl HistoryDiffModal {
    /// Creates an empty [`HistoryDiffModal`] ready to be opened with [`Self::open`].
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            target: None,
            diff_lines: Vec::new(),
            added_count: 0,
            removed_count: 0,
            loading: false,
            load_generation: 0,
            list_state: ListState::new(0, ListAlignment::Top, px(240.0)),
            focus_handle: cx.focus_handle(),
        }
    }

    /// Opens the modal immediately in a loading state while the current version and diff are
    /// computed on a background thread. Returns a generation token to pass to
    /// [`Self::finish_loading`].
    pub fn open_loading(
        &mut self,
        target: HistoryDiffTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.loading = true;
        self.diff_lines.clear();
        self.added_count = 0;
        self.removed_count = 0;
        self.list_state.reset(0);
        self.target = Some(target);
        window.focus(&self.focus_handle, cx);
        cx.notify();
        self.load_generation
    }

    /// Completes an in-flight background diff load started by [`Self::open_loading`].
    /// Ignores stale completions whose `generation` no longer matches.
    pub fn finish_loading(
        &mut self,
        generation: u64,
        current_text: String,
        lines: Vec<DiffLine>,
        cx: &mut Context<Self>,
    ) {
        self.finish_loading_inner(generation, None, current_text, lines, cx);
    }

    /// Completes an in-flight background diff load when both the full historical text
    /// (for a truncated preview row) and the current text were loaded off the UI thread.
    pub fn finish_loading_with_historical(
        &mut self,
        generation: u64,
        historical_text: String,
        current_text: String,
        lines: Vec<DiffLine>,
        cx: &mut Context<Self>,
    ) {
        self.finish_loading_inner(generation, Some(historical_text), current_text, lines, cx);
    }

    fn finish_loading_inner(
        &mut self,
        generation: u64,
        historical_text: Option<String>,
        current_text: String,
        lines: Vec<DiffLine>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.load_generation {
            return;
        }
        self.loading = false;
        self.added_count = lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Added)
            .count();
        self.removed_count = lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Removed)
            .count();
        self.diff_lines = lines;
        self.list_state.reset(self.diff_lines.len());
        if let Some(target) = self.target.as_mut() {
            if let Some(hist) = historical_text {
                target.historical_text = hist;
            }
            target.current_text = current_text;
        }
        cx.notify();
    }

    /// Cancels any pending background diff load (called when the modal is dismissed).
    pub fn cancel_loading(&mut self) {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.loading = false;
    }

    /// Returns `true` while the modal is waiting for a background diff computation.
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// Loads `target`, computes its line diff against `current_text` and focuses the modal.
    pub fn open(&mut self, target: HistoryDiffTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.loading = false;
        let lines = compute_line_diff(&target.historical_text, &target.current_text);
        self.added_count = lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Added)
            .count();
        self.removed_count = lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Removed)
            .count();
        self.diff_lines = lines;
        self.list_state.reset(self.diff_lines.len());
        self.target = Some(target);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Returns the number of rendered diff lines.
    pub fn diff_line_count(&self) -> usize {
        self.diff_lines.len()
    }

    /// Returns `(added_count, removed_count)` for the active diff.
    pub fn change_counts(&self) -> (usize, usize) {
        (self.added_count, self.removed_count)
    }

    /// Triggers revert for the currently displayed historical revision.
    pub fn trigger_revert(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        if self.loading || target.readonly || (self.added_count == 0 && self.removed_count == 0) {
            return;
        }
        cx.emit(HistoryDiffModalEvent::Revert(Box::new(target)));
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key.as_str() == "escape" {
            cx.stop_propagation();
            cx.emit(HistoryDiffModalEvent::Close);
        }
    }

    fn render_diff_row(&self, ix: usize, cx: &App) -> AnyElement {
        let Some(line) = self.diff_lines.get(ix) else {
            return div().into_any_element();
        };
        let (row_bg, gutter_color, marker) = match line.kind {
            DiffLineKind::Added => (cx.theme().success.opacity(0.14), cx.theme().success, "+"),
            DiffLineKind::Removed => (cx.theme().danger.opacity(0.14), cx.theme().danger, "-"),
            DiffLineKind::Context => (cx.theme().background, cx.theme().muted_foreground, " "),
        };
        let old_num = line.old_line.map_or_else(String::new, |n| n.to_string());
        let new_num = line.new_line.map_or_else(String::new, |n| n.to_string());

        h_flex()
            .id(SharedString::from(format!("history-diff-line-{ix}")))
            .w_full()
            .px_2()
            .py(px(1.0))
            .gap_2()
            .bg(row_bg)
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .items_start()
            .child(
                div()
                    .w(px(36.0))
                    .flex_shrink_0()
                    .text_right()
                    .text_color(cx.theme().muted_foreground)
                    .child(old_num),
            )
            .child(
                div()
                    .w(px(36.0))
                    .flex_shrink_0()
                    .text_right()
                    .text_color(cx.theme().muted_foreground)
                    .child(new_num),
            )
            .child(
                div()
                    .w(px(14.0))
                    .flex_shrink_0()
                    .font_semibold()
                    .text_color(gutter_color)
                    .child(marker),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(cx.theme().foreground)
                    .child(line.text.clone()),
            )
            .into_any_element()
    }
}

impl Render for HistoryDiffModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(target) = self.target.clone() else {
            return div().into_any_element();
        };
        let is_loading = self.loading;
        let is_identical = !is_loading && self.added_count == 0 && self.removed_count == 0;
        let revert_disabled = is_loading || target.readonly || is_identical;
        let revert_label = if target.restore_deleted_previous {
            t(keys::HISTORY_CTX_RESTORE_DELETED)
        } else {
            t(keys::HISTORY_CTX_REVERT)
        };
        let subtitle = format!(
            "{} · {}  →  {}",
            format_history_timestamp(target.created_at),
            target.author_label,
            t(keys::HISTORY_DIFF_CURRENT_LABEL),
        );
        let view = cx.entity().clone();

        div()
            .id("history-diff-modal-backdrop")
            .test_support()
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui_kit::black().opacity(0.45))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _ev: &MouseDownEvent, _window, cx| {
                    cx.emit(HistoryDiffModalEvent::Close);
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
                    .id("history-diff-modal-card")
                    .test_support()
                    .accessibility_id("history.diff-modal")
                    .aria_label(t(keys::HISTORY_DIFF_TITLE))
                    .w(px(780.0))
                    .max_w(px(920.0))
                    .h(px(560.0))
                    .max_h(px(680.0))
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius_lg)
                    .shadow_lg()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_mouse_down(MouseButton::Right, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_scroll(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .px_4()
                            .py_3()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .gap_0p5()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .min_w_0()
                                            .child(
                                                Icon::new(IconName::Eye)
                                                    .small()
                                                    .text_color(cx.theme().primary),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .text_color(cx.theme().foreground)
                                                    .truncate()
                                                    .child(target.entry_key.clone()),
                                            )
                                            .child(
                                                Tag::secondary()
                                                    .small()
                                                    .outline()
                                                    .child(target.locale.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .truncate()
                                            .child(subtitle),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .flex_shrink_0()
                                    .when(self.added_count > 0, |row| {
                                        row.child(
                                            Tag::success()
                                                .small()
                                                .outline()
                                                .child(format!("+{}", self.added_count)),
                                        )
                                    })
                                    .when(self.removed_count > 0, |row| {
                                        row.child(
                                            Tag::danger()
                                                .small()
                                                .outline()
                                                .child(format!("-{}", self.removed_count)),
                                        )
                                    })
                                    .child(with_tooltip(
                                        "history-diff-close-tip",
                                        t(keys::TOOLTIP_MODAL_CLOSE),
                                        Button::new("history-diff-close-btn")
                                            .accessibility_id("history.diff-modal.close")
                                            .accessibility_label(t(keys::TOOLTIP_MODAL_CLOSE))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::X)
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(HistoryDiffModalEvent::Close);
                                            })),
                                    )),
                            ),
                    )
                    .child(if is_loading {
                        v_flex()
                            .id("history-diff-loading-state")
                            .test_support()
                            .accessibility_id("history.diff-modal.loading")
                            .aria_label(t(keys::HISTORY_DIFF_LOADING))
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .px_6()
                            .child(Spinner::new().small().color(cx.theme().primary))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::HISTORY_DIFF_LOADING)),
                            )
                            .into_any_element()
                    } else if is_identical {
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .items_center()
                            .justify_center()
                            .px_6()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::HISTORY_DIFF_IDENTICAL)),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .id("history-diff-list-container")
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(
                                list(self.list_state.clone(), move |ix, _window, cx| {
                                    view.read(cx).render_diff_row(ix, cx)
                                })
                                .size_full(),
                            )
                            .vertical_scrollbar(&self.list_state)
                            .into_any_element()
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .px_4()
                            .py_2p5()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("history-diff-cancel-btn")
                                    .accessibility_id("history.diff-modal.cancel")
                                    .accessibility_label(t(keys::TOOLTIP_MODAL_CLOSE))
                                    .small()
                                    .outline()
                                    .label(t(keys::DIALOG_CANCEL_BTN))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(HistoryDiffModalEvent::Close);
                                    })),
                            )
                            .child(
                                Button::new("history-diff-revert-btn")
                                    .accessibility_id("history.diff-modal.revert")
                                    .accessibility_label(revert_label.clone())
                                    .small()
                                    .primary()
                                    .icon(IconName::Undo2)
                                    .label(revert_label)
                                    .disabled(revert_disabled)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.trigger_revert(cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
