//! Project-wide translation status overview rendered when a configured project is opened
//! or when its project root is selected in the left workspace tree.

use crate::i18n::{keys, source_format_label, t, tf};
use crate::workspace_model::CompileStatus;
use crate::{text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, Focusable as _,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list,
    px,
};
use polyglot_lib::{
    DuplicateKeyOccurrence, ExtraKeyEntry, LocaleItemState, LocaleStatusSummary,
    MessageStatusEntry, ProjectStatusSummary, SourceFormat, SpanInfo,
};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Navigation events emitted by [`ProjectSummaryView`] back to `PolyglotStudio`.
#[derive(Debug, Clone)]
pub enum ProjectSummaryEvent {
    /// Open the source/target file and jump cursor to the span's `(line, column)` if available.
    /// When `project_ix` is `Some`, `PolyglotStudio` focuses that project before jumping.
    JumpToSpan {
        project_ix: Option<usize>,
        span: SpanInfo,
    },
    /// Open `polyglot.toml` to configure locales or targets.
    OpenConfig,
    /// Open the workspace configuration editor for the active workspace overview.
    OpenWorkspaceConfig,
    /// Open the live message preview modal for a source message key.
    PreviewMessage {
        project_ix: Option<usize>,
        key: String,
    },
    /// Add the message's source text to the project's Protected Terms glossary,
    /// creating the glossary if it does not exist yet.
    DoNotTranslate {
        project_ix: Option<usize>,
        key: String,
        source_preview: String,
    },
    /// Delete a message key (including multiline declarations) across all language files in the
    /// project and re-compile outputs.
    DeleteMessage {
        project_ix: Option<usize>,
        key: String,
    },
}

/// Snapshot of a single project within a workspace, passed to [`ProjectSummaryView::sync_workspace`].
#[derive(Debug, Clone)]
pub struct WorkspaceProjectSlice {
    pub project_ix: usize,
    pub project_name: String,
    pub project_root: PathBuf,
    pub source_format: SourceFormat,
    pub source_locale: String,
    pub target_count: usize,
    pub compile_status: CompileStatus,
    pub summary: Option<ProjectStatusSummary>,
}

#[derive(Debug, Clone)]
struct WorkspaceProjectGroup {
    project_ix: usize,
    project_name: String,
    project_root: PathBuf,
    source_format: SourceFormat,
    source_locale: String,
    item_range: Range<usize>,
}

#[derive(Debug, Clone)]
struct WorkspaceAggregation {
    project_count: usize,
    overall_completion_pct: Option<u8>,
    groups: Vec<WorkspaceProjectGroup>,
    item_group_ix: Vec<usize>,
    dup_group_ix: Vec<usize>,
    extra_group_ix: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SummaryFilter {
    #[default]
    All,
    Issues,
    Missing,
    Untranslated,
    Protected,
    Duplicates,
    Extra,
    Translated,
}

/// Number of fixed top rows when a summary is loaded (`Header`, `StatsStrip`, `LocalesSection`,
/// `FilterToolbar`). Filtering and searching only splice rows at indices `PREFIX_ROW_COUNT..`.
const PREFIX_ROW_COUNT: usize = 4;

/// Estimated row height used to seed unmeasured items so the scrollbar thumb is sized accurately
/// on the first frame without eagerly measuring off-screen rows.
const ESTIMATED_ROW_HEIGHT_PX: f32 = 68.0;

/// Overdraw buffer above and below the viewport to prevent flicker during fast scrolling.
const LIST_OVERDRAW_PX: f32 = 240.0;

#[derive(Debug, Clone, PartialEq, Eq)]
enum SummaryRow {
    Header,
    StatsStrip,
    LocalesSection,
    FilterToolbar,
    DuplicatesHeading {
        count: usize,
    },
    DuplicateItem {
        dup_ix: usize,
        is_first: bool,
        is_last: bool,
    },
    ExtrasHeading {
        count: usize,
    },
    ExtraItem {
        extra_ix: usize,
        is_first: bool,
        is_last: bool,
    },
    MessagesHeading {
        shown: usize,
        total: usize,
    },
    MessagesEmpty {
        no_source_messages: bool,
    },
    ProjectGroupHeading {
        group_ix: usize,
        shown: usize,
        total: usize,
        is_first_group: bool,
    },
    MessageItem {
        item_ix: usize,
        is_first: bool,
        is_last: bool,
        is_group_end: bool,
    },
}

/// Interactive project or workspace overview backed by [`ProjectStatusSummary`].
pub struct ProjectSummaryView {
    project_name: String,
    project_root: PathBuf,
    source_format: SourceFormat,
    source_locale: String,
    target_count: usize,
    compile_status: CompileStatus,
    summary: Option<Arc<ProjectStatusSummary>>,
    workspace_agg: Option<WorkspaceAggregation>,
    list_state: ListState,
    cached_rows: Vec<SummaryRow>,
    cached_visible_locales: Vec<usize>,
    cached_issues_count: usize,
    search_input: Entity<InputState>,
    search_query: String,
    filter: SummaryFilter,
    locale_filter: Option<String>,
    has_protected_glossary: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProjectSummaryEvent> for ProjectSummaryView {}

impl ProjectSummaryView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(t(keys::SUMMARY_SEARCH_PLACEHOLDER)));
        let search_sub = cx.subscribe_in(&search_input, window, Self::on_search_event);

        Self {
            project_name: String::new(),
            project_root: PathBuf::new(),
            source_format: SourceFormat::default(),
            source_locale: String::new(),
            target_count: 0,
            compile_status: CompileStatus::NoProject,
            summary: None,
            workspace_agg: None,
            list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            cached_rows: Vec::new(),
            cached_visible_locales: Vec::new(),
            cached_issues_count: 0,
            search_input,
            search_query: String::new(),
            filter: SummaryFilter::All,
            locale_filter: None,
            has_protected_glossary: false,
            _subscriptions: vec![search_sub],
        }
    }

    /// Sets whether an active Protected glossary (project, workspace or global) applies to this scope.
    pub fn set_has_protected_glossary(&mut self, has_protected: bool) {
        self.has_protected_glossary = has_protected;
    }

    /// Synchronizes metadata and the latest cached [`ProjectStatusSummary`] into this view.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_project(
        &mut self,
        project_name: String,
        project_root: PathBuf,
        source_format: SourceFormat,
        source_locale: String,
        target_count: usize,
        compile_status: CompileStatus,
        summary: Option<ProjectStatusSummary>,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_name = project_name;
        self.project_root = project_root;
        self.source_format = source_format;
        self.source_locale = source_locale;
        self.target_count = target_count;
        self.compile_status = compile_status;
        self.summary = summary.map(Arc::new);
        self.workspace_agg = None;

        self.reset_or_prune_filters(reset_filters, window, cx);
        self.rebuild_rows(reset_filters, cx);
        cx.notify();
    }

    /// Synchronizes a cumulative workspace overview across all member projects.
    pub fn sync_workspace(
        &mut self,
        workspace_name: String,
        workspace_root: PathBuf,
        slices: Vec<WorkspaceProjectSlice>,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_name = workspace_name;
        self.project_root = workspace_root;
        self.source_format = SourceFormat::default();
        self.source_locale = String::new();
        self.target_count = slices.iter().map(|s| s.target_count).sum();
        self.compile_status = aggregate_compile_status(&slices);

        let (summary, agg) = aggregate_workspace_slices(&slices);
        self.summary = summary.map(Arc::new);
        self.workspace_agg = agg;

        self.reset_or_prune_filters(reset_filters, window, cx);
        self.rebuild_rows(reset_filters, cx);
        cx.notify();
    }

    fn reset_or_prune_filters(
        &mut self,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if reset_filters {
            self.filter = SummaryFilter::All;
            self.locale_filter = None;
            if !self.search_query.is_empty() {
                self.search_query.clear();
                self.search_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                });
            }
        } else if let Some(ref active_loc) = self.locale_filter {
            let still_present = self
                .summary
                .as_ref()
                .is_some_and(|s| s.locales.iter().any(|l| l.locale == *active_loc));
            if !still_present {
                self.locale_filter = None;
            }
        }
    }

    fn rebuild_rows(&mut self, reset_scroll: bool, cx: &App) {
        let old_len = self.cached_rows.len();
        let Some(summary) = self.summary.as_ref() else {
            self.cached_rows.clear();
            self.cached_visible_locales.clear();
            self.cached_issues_count = 0;
            self.list_state.reset(0);
            return;
        };

        let groups = self
            .workspace_agg
            .as_ref()
            .map(|a| a.groups.as_slice())
            .unwrap_or(&[]);
        let built = build_summary_rows_with_groups(
            summary,
            &self.source_locale,
            groups,
            self.filter,
            self.locale_filter.as_deref(),
            &self.search_query,
        );
        self.cached_visible_locales = built.visible_locales;
        self.cached_issues_count = built.issues_count;
        self.cached_rows = built.rows;

        let new_len = self.cached_rows.len();
        if reset_scroll || old_len < PREFIX_ROW_COUNT {
            self.list_state
                .reset_with_uniform_height(new_len, px(ESTIMATED_ROW_HEIGHT_PX));
            // Keep the search input row alive for keyboard interaction even when scrolled out of view.
            let search_focus = self.search_input.focus_handle(cx);
            self.list_state.splice_focusable(3..4, [Some(search_focus)]);
        } else {
            self.list_state.remeasure_items(0..PREFIX_ROW_COUNT);
            self.list_state
                .splice(PREFIX_ROW_COUNT..old_len, new_len - PREFIX_ROW_COUNT);
        }
    }

    fn on_search_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change) {
            let next = state.read(cx).value().to_string();
            if self.search_query != next {
                self.search_query = next;
                self.rebuild_rows(false, cx);
                cx.notify();
            }
        }
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_query.clear();
        self.search_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.rebuild_rows(false, cx);
        cx.notify();
    }

    fn format_span_for(root: &Path, span: &SpanInfo) -> Option<String> {
        let file = span.file.as_ref()?;
        let rel = file.strip_prefix(root).unwrap_or(file.as_path());
        let mut out = rel.display().to_string();
        if let Some(line) = span.line {
            out.push_str(&format!(":{line}"));
        }
        Some(out)
    }

    fn item_project_context(&self, item_ix: usize) -> (Option<usize>, &Path) {
        if let Some(agg) = self.workspace_agg.as_ref()
            && let Some(&group_ix) = agg.item_group_ix.get(item_ix)
            && let Some(group) = agg.groups.get(group_ix)
        {
            return (Some(group.project_ix), &group.project_root);
        }
        (None, &self.project_root)
    }

    fn dup_project_context(&self, dup_ix: usize) -> (Option<usize>, &Path, Option<&str>) {
        if let Some(agg) = self.workspace_agg.as_ref()
            && let Some(&group_ix) = agg.dup_group_ix.get(dup_ix)
            && let Some(group) = agg.groups.get(group_ix)
        {
            return (
                Some(group.project_ix),
                &group.project_root,
                Some(&group.project_name),
            );
        }
        (None, &self.project_root, None)
    }

    fn extra_project_context(&self, extra_ix: usize) -> (Option<usize>, &Path, Option<&str>) {
        if let Some(agg) = self.workspace_agg.as_ref()
            && let Some(&group_ix) = agg.extra_group_ix.get(extra_ix)
            && let Some(group) = agg.groups.get(group_ix)
        {
            return (
                Some(group.project_ix),
                &group.project_root,
                Some(&group.project_name),
            );
        }
        (None, &self.project_root, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_stat_tile(
        &self,
        id: &'static str,
        accessibility_id: &'static str,
        label: String,
        value: String,
        tooltip_text: String,
        accent: Option<gpui_kit::Hsla>,
        filter_target: Option<SummaryFilter>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_selected = filter_target.is_some_and(|f| self.filter == f);
        let border_col = if is_selected {
            cx.theme().primary
        } else {
            cx.theme().border
        };
        let value_col = accent.unwrap_or(cx.theme().foreground);
        let aria = format!("{label}: {value}");

        v_flex()
            .id(id)
            .accessibility_id(accessibility_id)
            .aria_label(aria)
            .tooltip(text_tooltip(tooltip_text))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .flex_1()
            .min_w(px(116.))
            .px_3()
            .py_2()
            .gap_0p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(border_col)
            .bg(if is_selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().secondary.opacity(0.35)
            })
            .when_some(filter_target, |tile, target| {
                tile.cursor_pointer()
                    .hover(|s| s.border_color(cx.theme().primary.opacity(0.65)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = if this.filter == target {
                            SummaryFilter::All
                        } else {
                            target
                        };
                        this.rebuild_rows(false, cx);
                        cx.notify();
                    }))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .text_color(value_col)
                    .child(value),
            )
    }

    fn render_locale_row(
        &self,
        ix: usize,
        loc: &LocaleStatusSummary,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_selected = self.locale_filter.as_deref() == Some(loc.locale.as_str());
        let pct = loc.completion_percent();
        let locale_owned = loc.locale.clone();
        let bar_color = if loc.duplicate_count > 0 || loc.missing_count > 0 {
            cx.theme().danger
        } else if loc.untranslated_count > 0 || loc.extra_count > 0 {
            cx.theme().warning
        } else {
            cx.theme().success
        };

        let locale_tip = tf(
            keys::TOOLTIP_SUMMARY_LOCALE_ROW,
            &[("locale", loc.locale.as_str().into())],
        );

        h_flex()
            .id(("summary-locale-row", ix))
            .accessibility_id(format!("summary.locale.{}", loc.locale))
            .aria_label(locale_tip.clone())
            .tooltip(text_tooltip(locale_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .w_full()
            .px_3()
            .py_2()
            .gap_3()
            .items_center()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(if is_selected {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if is_selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().background
            })
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.35)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.locale_filter.as_deref() == Some(locale_owned.as_str()) {
                    this.locale_filter = None;
                } else {
                    this.locale_filter = Some(locale_owned.clone());
                }
                this.rebuild_rows(false, cx);
                cx.notify();
            }))
            .child(
                div()
                    .w(px(72.))
                    .flex_shrink_0()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(if loc.is_source {
                        tf(
                            keys::SUMMARY_SOURCE_LOCALE_BADGE,
                            &[("locale", loc.locale.as_str().into())],
                        )
                    } else {
                        loc.locale.clone()
                    }),
            )
            .when(!loc.is_source, |row| {
                row.child(
                    h_flex()
                        .w(px(140.))
                        .flex_shrink_0()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .h(px(6.))
                                .rounded_full()
                                .bg(cx.theme().secondary)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui_kit::relative(f32::from(pct) / 100.0))
                                        .bg(bar_color),
                                ),
                        )
                        .child(
                            div()
                                .w(px(34.))
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("{pct}%")),
                        ),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_1p5()
                    .items_center()
                    .when(!loc.is_source, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_TRANSLATED,
                                &[("count", loc.translated_count.into())],
                            ),
                            cx.theme().success,
                            cx,
                        ))
                    })
                    .when(loc.untranslated_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_UNTRANSLATED,
                                &[("count", loc.untranslated_count.into())],
                            ),
                            cx.theme().warning,
                            cx,
                        ))
                    })
                    .when(loc.missing_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_MISSING,
                                &[("count", loc.missing_count.into())],
                            ),
                            cx.theme().danger,
                            cx,
                        ))
                    })
                    .when(loc.duplicate_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_DUPLICATES,
                                &[("count", loc.duplicate_count.into())],
                            ),
                            cx.theme().danger,
                            cx,
                        ))
                    })
                    .when(loc.extra_count > 0, |chips| {
                        chips.child(status_chip(
                            tf(
                                keys::SUMMARY_LOCALE_EXTRA,
                                &[("count", loc.extra_count.into())],
                            ),
                            cx.theme().warning,
                            cx,
                        ))
                    }),
            )
    }

    fn render_item_row(
        &self,
        ix: usize,
        item: &MessageStatusEntry,
        is_first: bool,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (project_ix, project_root) = self.item_project_context(ix);
        let source_span = item.source_span.clone();
        let source_loc_label = Self::format_span_for(project_root, &item.source_span);
        let source_dup_span = item.source_duplicates.first().cloned();

        let visible_locales: Vec<(String, polyglot_lib::LocaleItemStatus)> =
            if let Some(ref active_loc) = self.locale_filter {
                item.locales
                    .get(active_loc)
                    .map(|s| vec![(active_loc.clone(), s.clone())])
                    .unwrap_or_default()
            } else {
                item.locales
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            };

        let source_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_SOURCE,
            &[("key", item.key.as_str().into())],
        );
        let source_dup_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_SOURCE_DUPLICATE,
            &[("key", item.key.as_str().into())],
        );

        let card_border = cx.theme().border;
        let radius = cx.theme().radius;

        let row_source_span = source_span.clone();
        let menu_key = item.key.clone();
        let menu_source_preview = item.source_preview.clone();
        let summary_view = cx.entity().clone();

        h_flex()
            .id(("summary-item-row", ix))
            .accessibility_id(format!("summary.item.{ix}"))
            .aria_label(item.key.clone())
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(if is_last {
                card_border
            } else {
                card_border.opacity(0.6)
            })
            .when(is_first, |row| {
                row.border_t_1().border_color(card_border).rounded_t(radius)
            })
            .when(is_last, |row| row.rounded_b(radius))
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.28)))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ProjectSummaryEvent::JumpToSpan {
                    project_ix,
                    span: row_source_span.clone(),
                });
            }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .id(("summary-item-key", ix))
                                    .accessibility_id(format!("summary.item.{ix}.key"))
                                    .aria_label(source_tip.clone())
                                    .tooltip(text_tooltip(source_tip))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_2()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(ProjectSummaryEvent::JumpToSpan {
                                            project_ix,
                                            span: source_span.clone(),
                                        });
                                    }))
                                    .child(
                                        div()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .truncate()
                                            .child(SharedString::from(item.key.clone())),
                                    )
                                    .when_some(source_loc_label, |row, loc_text| {
                                        row.child(
                                            div()
                                                .font_family(cx.theme().mono_font_family.clone())
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .flex_shrink_0()
                                                .child(SharedString::from(loc_text)),
                                        )
                                    }),
                            )
                            .when_some(source_dup_span, |row, dup_span| {
                                row.child(
                                    div()
                                        .id(("summary-item-src-dup", ix))
                                        .accessibility_id(format!(
                                            "summary.item.{ix}.source-duplicate"
                                        ))
                                        .aria_label(source_dup_tip.clone())
                                        .tooltip(text_tooltip(source_dup_tip))
                                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(ProjectSummaryEvent::JumpToSpan {
                                                project_ix,
                                                span: dup_span.clone(),
                                            });
                                        }))
                                        .child(status_chip(
                                            t(keys::SUMMARY_BADGE_DUPLICATE),
                                            cx.theme().danger,
                                            cx,
                                        )),
                                )
                            }),
                    )
                    .when(!item.source_preview.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(SharedString::from(item.source_preview.clone())),
                        )
                    })
                    .when(!visible_locales.is_empty(), |col| {
                        let fallback_span = item.source_span.clone();
                        let item_key = item.key.clone();
                        col.child(h_flex().flex_wrap().gap_1p5().pt_0p5().children(
                            visible_locales.into_iter().enumerate().map(
                                move |(loc_ix, (loc_code, loc_status))| {
                                    let (label, tip, color, jump_span) = match &loc_status.state {
                                        LocaleItemState::Translated { span, .. } => (
                                            tf(
                                                keys::SUMMARY_BADGE_TRANSLATED,
                                                &[("locale", loc_code.as_str().into())],
                                            ),
                                            tf(
                                                keys::TOOLTIP_SUMMARY_JUMP_LOCALE_TRANSLATED,
                                                &[
                                                    ("locale", loc_code.as_str().into()),
                                                    ("key", item_key.as_str().into()),
                                                ],
                                            ),
                                            cx.theme().success,
                                            span.clone(),
                                        ),
                                        LocaleItemState::Protected { span, .. } => (
                                            tf(
                                                keys::SUMMARY_BADGE_PROTECTED,
                                                &[("locale", loc_code.as_str().into())],
                                            ),
                                            tf(
                                                keys::TOOLTIP_SUMMARY_JUMP_LOCALE_PROTECTED,
                                                &[
                                                    ("locale", loc_code.as_str().into()),
                                                    ("key", item_key.as_str().into()),
                                                ],
                                            ),
                                            cx.theme().info,
                                            span.clone(),
                                        ),
                                        LocaleItemState::Untranslated { span, .. } => (
                                            tf(
                                                keys::SUMMARY_BADGE_UNTRANSLATED,
                                                &[("locale", loc_code.as_str().into())],
                                            ),
                                            tf(
                                                keys::TOOLTIP_SUMMARY_JUMP_LOCALE_UNTRANSLATED,
                                                &[
                                                    ("locale", loc_code.as_str().into()),
                                                    ("key", item_key.as_str().into()),
                                                ],
                                            ),
                                            cx.theme().warning,
                                            span.clone(),
                                        ),
                                        LocaleItemState::Missing => (
                                            tf(
                                                keys::SUMMARY_BADGE_MISSING,
                                                &[("locale", loc_code.as_str().into())],
                                            ),
                                            tf(
                                                keys::TOOLTIP_SUMMARY_JUMP_LOCALE_MISSING,
                                                &[
                                                    ("locale", loc_code.as_str().into()),
                                                    ("key", item_key.as_str().into()),
                                                ],
                                            ),
                                            cx.theme().danger,
                                            fallback_span.clone(),
                                        ),
                                    };
                                    let dup_span = loc_status.duplicates.first().cloned();
                                    let loc_dup_tip = tf(
                                        keys::TOOLTIP_SUMMARY_JUMP_LOCALE_DUPLICATE,
                                        &[
                                            ("locale", loc_code.as_str().into()),
                                            ("key", item_key.as_str().into()),
                                        ],
                                    );

                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .child(
                                            div()
                                                .id(("summary-item-loc", ix * 1024 + loc_ix))
                                                .accessibility_id(format!(
                                                    "summary.item.{ix}.locale.{loc_code}"
                                                ))
                                                .aria_label(tip.clone())
                                                .tooltip(text_tooltip(tip))
                                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.emit(ProjectSummaryEvent::JumpToSpan {
                                                        project_ix,
                                                        span: jump_span.clone(),
                                                    });
                                                }))
                                                .child(status_chip(label, color, cx)),
                                        )
                                        .when_some(dup_span, |wrap, d_span| {
                                            wrap.child(self.render_duplicate_badge(
                                                ix,
                                                loc_ix,
                                                project_ix,
                                                &loc_code,
                                                loc_dup_tip,
                                                d_span,
                                                cx,
                                            ))
                                        })
                                },
                            ),
                        ))
                    }),
            )
            .context_menu(move |menu, _window, _cx| {
                let view_preview = summary_view.clone();
                let key_preview = menu_key.clone();
                let view_dnt = summary_view.clone();
                let key_dnt = menu_key.clone();
                let preview_dnt = menu_source_preview.clone();
                let view_delete = summary_view.clone();
                let key_delete = menu_key.clone();
                menu.item(
                    PopupMenuItem::new(t(keys::SUMMARY_CTX_PREVIEW_MESSAGE))
                        .icon(IconName::Play)
                        .on_click(move |_, _window, cx| {
                            view_preview.update(cx, |_, cx| {
                                cx.emit(ProjectSummaryEvent::PreviewMessage {
                                    project_ix,
                                    key: key_preview.clone(),
                                });
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(t(keys::SUMMARY_CTX_DO_NOT_TRANSLATE))
                        .icon(IconName::Lock)
                        .on_click(move |_, _window, cx| {
                            view_dnt.update(cx, |_, cx| {
                                cx.emit(ProjectSummaryEvent::DoNotTranslate {
                                    project_ix,
                                    key: key_dnt.clone(),
                                    source_preview: preview_dnt.clone(),
                                });
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(t(keys::SUMMARY_CTX_DELETE_MESSAGE))
                        .icon(IconName::Trash)
                        .danger()
                        .on_click(move |_, _window, cx| {
                            view_delete.update(cx, |_, cx| {
                                cx.emit(ProjectSummaryEvent::DeleteMessage {
                                    project_ix,
                                    key: key_delete.clone(),
                                });
                            });
                        }),
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_duplicate_badge(
        &self,
        ix: usize,
        loc_ix: usize,
        project_ix: Option<usize>,
        loc_code: &str,
        loc_dup_tip: String,
        d_span: SpanInfo,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(("summary-item-loc-dup", ix * 1024 + loc_ix))
            .accessibility_id(format!("summary.item.{ix}.locale.{loc_code}.duplicate"))
            .aria_label(loc_dup_tip.clone())
            .tooltip(text_tooltip(loc_dup_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(ProjectSummaryEvent::JumpToSpan {
                    project_ix,
                    span: d_span.clone(),
                });
            }))
            .child(status_chip(
                t(keys::SUMMARY_BADGE_DUPLICATE),
                cx.theme().danger,
                cx,
            ))
    }

    fn render_extra_row(
        &self,
        ix: usize,
        extra: &ExtraKeyEntry,
        is_first: bool,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (project_ix, project_root, project_name) = self.extra_project_context(ix);
        let project_tag = project_name.map(str::to_owned);
        let span = extra.span.clone();
        let loc_label = Self::format_span_for(project_root, &extra.span);
        let extra_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_EXTRA,
            &[
                ("key", extra.key.as_str().into()),
                ("locale", extra.locale.as_str().into()),
            ],
        );

        let card_border = cx.theme().warning.opacity(0.4);
        let radius = cx.theme().radius;

        v_flex()
            .id(("summary-extra-row", ix))
            .accessibility_id(format!("summary.extra.{ix}"))
            .aria_label(extra_tip.clone())
            .tooltip(text_tooltip(extra_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .w_full()
            .px_3()
            .py_2()
            .gap_0p5()
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(card_border)
            .when(is_first, |row| row.border_t_1().rounded_t(radius))
            .when(is_last, |row| row.rounded_b(radius))
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.28)))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ProjectSummaryEvent::JumpToSpan {
                    project_ix,
                    span: span.clone(),
                });
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when_some(project_tag, |row, pname| {
                        row.child(Tag::secondary().small().outline().child(pname))
                    })
                    .child(status_chip(extra.locale.clone(), cx.theme().warning, cx))
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(SharedString::from(extra.key.clone())),
                    )
                    .when_some(loc_label, |row, loc_text| {
                        row.child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .flex_shrink_0()
                                .child(SharedString::from(loc_text)),
                        )
                    }),
            )
            .when(!extra.preview.is_empty(), |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(SharedString::from(extra.preview.clone())),
                )
            })
    }

    fn render_duplicate_row(
        &self,
        ix: usize,
        dup: &DuplicateKeyOccurrence,
        is_first: bool,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (project_ix, project_root, project_name) = self.dup_project_context(ix);
        let project_tag = project_name.map(str::to_owned);
        let first_span = dup.first_span.clone();
        let dup_span = dup.duplicate_span.clone();
        let first_loc_str =
            Self::format_span_for(project_root, &dup.first_span).unwrap_or_else(|| "?".to_string());
        let dup_loc_str = Self::format_span_for(project_root, &dup.duplicate_span)
            .unwrap_or_else(|| "?".to_string());

        let first_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_DUP_FIRST,
            &[
                ("key", dup.key.as_str().into()),
                ("location", first_loc_str.as_str().into()),
            ],
        );
        let again_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_DUP_AGAIN,
            &[
                ("key", dup.key.as_str().into()),
                ("location", dup_loc_str.as_str().into()),
            ],
        );

        let card_border = cx.theme().danger.opacity(0.4);
        let radius = cx.theme().radius;

        h_flex()
            .id(("summary-dup-row", ix))
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .flex_wrap()
            .items_center()
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(card_border)
            .when(is_first, |row| row.border_t_1().rounded_t(radius))
            .when(is_last, |row| row.rounded_b(radius))
            .when_some(project_tag, |row, pname| {
                row.child(Tag::secondary().small().outline().child(pname))
            })
            .child(status_chip(dup.locale.clone(), cx.theme().danger, cx))
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(SharedString::from(dup.key.clone())),
            )
            .child(
                div()
                    .id(("summary-dup-first", ix))
                    .accessibility_id(format!("summary.duplicate.{ix}.first"))
                    .aria_label(first_tip.clone())
                    .tooltip(text_tooltip(first_tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .cursor_pointer()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .hover(|s| s.text_color(cx.theme().primary))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectSummaryEvent::JumpToSpan {
                            project_ix,
                            span: first_span.clone(),
                        });
                    }))
                    .child(tf(
                        keys::SUMMARY_DUPLICATE_FIRST,
                        &[("location", first_loc_str.as_str().into())],
                    )),
            )
            .child(
                div()
                    .id(("summary-dup-again", ix))
                    .accessibility_id(format!("summary.duplicate.{ix}.again"))
                    .aria_label(again_tip.clone())
                    .tooltip(text_tooltip(again_tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .cursor_pointer()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .hover(|s| s.text_color(cx.theme().primary))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectSummaryEvent::JumpToSpan {
                            project_ix,
                            span: dup_span.clone(),
                        });
                    }))
                    .child(tf(
                        keys::SUMMARY_DUPLICATE_AGAIN,
                        &[("location", dup_loc_str.as_str().into())],
                    )),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_filter_pill(
        &self,
        id: &'static str,
        accessibility_id: &'static str,
        target: SummaryFilter,
        label: String,
        tooltip_text: String,
        count: Option<usize>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.filter == target;
        let text = match count {
            Some(c) if c > 0 => format!("{label} ({c})"),
            _ => label,
        };
        with_tooltip(
            SharedString::from(format!("summary-filter-tip-{id}")),
            tooltip_text,
            Button::new(id)
                .accessibility_id(accessibility_id)
                .xsmall()
                .map(|btn| if active { btn.primary() } else { btn.outline() })
                .label(text)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = target;
                    this.rebuild_rows(false, cx);
                    cx.notify();
                })),
        )
    }
    fn render_virtual_row(
        &mut self,
        ix: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.cached_rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let Some(summary) = self.summary.clone() else {
            return div().into_any_element();
        };
        let is_very_last = ix + 1 == self.cached_rows.len();

        let inner: AnyElement = match row {
            SummaryRow::Header => self.render_header_row(cx),
            SummaryRow::StatsStrip => {
                let completion_pct = self
                    .workspace_agg
                    .as_ref()
                    .map(|a| a.overall_completion_pct)
                    .unwrap_or_else(|| summary.overall_completion_percent());
                let coverage_text = completion_pct
                    .map(|p| format!("{p}%"))
                    .unwrap_or_else(|| "—".to_string());
                let coverage_accent = completion_pct.map(|p| {
                    if p == 100
                        && summary.total_duplicate_keys == 0
                        && summary.total_extra_keys == 0
                    {
                        cx.theme().success
                    } else if p >= 50 {
                        cx.theme().warning
                    } else {
                        cx.theme().danger
                    }
                });

                h_flex()
                    .w_full()
                    .pb_5()
                    .flex_wrap()
                    .gap_2p5()
                    .child(self.render_stat_tile(
                        "stat-messages",
                        "summary.stat.messages",
                        t(keys::SUMMARY_STAT_MESSAGES),
                        summary.total_messages.to_string(),
                        t(keys::TOOLTIP_SUMMARY_STAT_MESSAGES),
                        None,
                        Some(SummaryFilter::All),
                        cx,
                    ))
                    .child(self.render_stat_tile(
                        "stat-coverage",
                        "summary.stat.coverage",
                        t(keys::SUMMARY_STAT_COVERAGE),
                        coverage_text,
                        t(keys::TOOLTIP_SUMMARY_STAT_COVERAGE),
                        coverage_accent,
                        Some(SummaryFilter::Translated),
                        cx,
                    ))
                    .child(self.render_stat_tile(
                        "stat-missing",
                        "summary.stat.missing",
                        t(keys::SUMMARY_STAT_MISSING),
                        summary.total_missing_keys.to_string(),
                        t(keys::TOOLTIP_SUMMARY_STAT_MISSING),
                        (summary.total_missing_keys > 0).then(|| cx.theme().danger),
                        Some(SummaryFilter::Missing),
                        cx,
                    ))
                    .child(self.render_stat_tile(
                        "stat-untranslated",
                        "summary.stat.untranslated",
                        t(keys::SUMMARY_STAT_UNTRANSLATED),
                        summary.total_untranslated.to_string(),
                        t(keys::TOOLTIP_SUMMARY_STAT_UNTRANSLATED),
                        (summary.total_untranslated > 0).then(|| cx.theme().warning),
                        Some(SummaryFilter::Untranslated),
                        cx,
                    ))
                    .when(
                        summary.total_protected > 0 || self.has_protected_glossary,
                        |row| {
                            row.child(self.render_stat_tile(
                                "stat-protected",
                                "summary.stat.protected",
                                t(keys::SUMMARY_STAT_PROTECTED),
                                summary.total_protected.to_string(),
                                t(keys::TOOLTIP_SUMMARY_STAT_PROTECTED),
                                (summary.total_protected > 0).then(|| cx.theme().info),
                                Some(SummaryFilter::Protected),
                                cx,
                            ))
                        },
                    )
                    .child(self.render_stat_tile(
                        "stat-duplicates",
                        "summary.stat.duplicates",
                        t(keys::SUMMARY_STAT_DUPLICATES),
                        summary.total_duplicate_keys.to_string(),
                        t(keys::TOOLTIP_SUMMARY_STAT_DUPLICATES),
                        (summary.total_duplicate_keys > 0).then(|| cx.theme().danger),
                        Some(SummaryFilter::Duplicates),
                        cx,
                    ))
                    .child(self.render_stat_tile(
                        "stat-extra",
                        "summary.stat.extra",
                        t(keys::SUMMARY_STAT_EXTRA),
                        summary.total_extra_keys.to_string(),
                        t(keys::TOOLTIP_SUMMARY_STAT_EXTRA),
                        (summary.total_extra_keys > 0).then(|| cx.theme().warning),
                        Some(SummaryFilter::Extra),
                        cx,
                    ))
                    .into_any_element()
            }
            SummaryRow::LocalesSection => v_flex()
                .w_full()
                .pb_5()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::SUMMARY_LOCALES_HEADING)),
                )
                .child(if self.cached_visible_locales.is_empty() {
                    h_flex()
                        .w_full()
                        .px_3()
                        .py_2p5()
                        .gap_3()
                        .items_center()
                        .justify_between()
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t(keys::SUMMARY_NO_TARGET_LOCALES)),
                        )
                        .when(self.workspace_agg.is_none(), |row| {
                            row.child(with_tooltip(
                                "summary-configure-locales-tip",
                                t(keys::TOOLTIP_SUMMARY_CONFIGURE_LOCALES),
                                Button::new("summary-configure-locales-btn")
                                    .accessibility_id("summary.configure-locales")
                                    .xsmall()
                                    .outline()
                                    .icon(IconName::Settings2)
                                    .label(t(keys::SUMMARY_ADD_LOCALES_BTN))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(ProjectSummaryEvent::OpenConfig);
                                    })),
                            ))
                        })
                        .into_any_element()
                } else {
                    v_flex()
                        .w_full()
                        .gap_1p5()
                        .children(self.cached_visible_locales.iter().enumerate().filter_map(
                            |(row_ix, &loc_ix)| {
                                summary
                                    .locales
                                    .get(loc_ix)
                                    .map(|loc| self.render_locale_row(row_ix, loc, cx))
                            },
                        ))
                        .into_any_element()
                })
                .into_any_element(),
            SummaryRow::FilterToolbar => {
                let has_search = !self.search_query.is_empty();
                let active_locale_filter = self.locale_filter.clone();
                let issues_count = self.cached_issues_count;

                v_flex()
                    .w_full()
                    .pb_5()
                    .gap_2()
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .id("summary-search-wrap")
                                    .flex_1()
                                    .min_w_0()
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_SUMMARY_SEARCH)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .child(
                                        Input::new(&self.search_input)
                                            .accessibility_id("summary.search")
                                            .aria_label(t(keys::TOOLTIP_SUMMARY_SEARCH))
                                            .small()
                                            .suffix(if has_search {
                                                with_tooltip(
                                                    "summary-search-clear-tip",
                                                    t(keys::TOOLTIP_SUMMARY_SEARCH_CLEAR),
                                                    Button::new("summary-search-clear-btn")
                                                        .accessibility_id("summary.search.clear")
                                                        .accessibility_label(t(
                                                            keys::TOOLTIP_SUMMARY_SEARCH_CLEAR,
                                                        ))
                                                        .xsmall()
                                                        .ghost()
                                                        .icon(IconName::X)
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.clear_search(window, cx);
                                                            },
                                                        )),
                                                )
                                                .into_any_element()
                                            } else {
                                                div().into_any_element()
                                            }),
                                    ),
                            )
                            .when_some(active_locale_filter, |bar, loc| {
                                let clear_tip = tf(
                                    keys::TOOLTIP_SUMMARY_LOCALE_FILTER_CLEAR,
                                    &[("locale", loc.as_str().into())],
                                );
                                bar.child(with_tooltip(
                                    "summary-clear-locale-filter-tip",
                                    clear_tip,
                                    Button::new("summary-clear-locale-filter")
                                        .accessibility_id("summary.locale-filter.clear")
                                        .xsmall()
                                        .primary()
                                        .icon(IconName::X)
                                        .label(tf(
                                            keys::SUMMARY_LOCALE_FILTER_CLEAR,
                                            &[("locale", loc.as_str().into())],
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.locale_filter = None;
                                            this.rebuild_rows(false, cx);
                                            cx.notify();
                                        })),
                                ))
                            }),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap_1p5()
                            .child(self.render_filter_pill(
                                "filter-all",
                                "summary.filter.all",
                                SummaryFilter::All,
                                t(keys::SUMMARY_FILTER_ALL),
                                t(keys::TOOLTIP_SUMMARY_FILTER_ALL),
                                Some(summary.total_messages),
                                cx,
                            ))
                            .child(self.render_filter_pill(
                                "filter-issues",
                                "summary.filter.issues",
                                SummaryFilter::Issues,
                                t(keys::SUMMARY_FILTER_ISSUES),
                                t(keys::TOOLTIP_SUMMARY_FILTER_ISSUES),
                                Some(issues_count),
                                cx,
                            ))
                            .child(self.render_filter_pill(
                                "filter-missing",
                                "summary.filter.missing",
                                SummaryFilter::Missing,
                                t(keys::SUMMARY_FILTER_MISSING),
                                t(keys::TOOLTIP_SUMMARY_FILTER_MISSING),
                                Some(summary.total_missing_keys),
                                cx,
                            ))
                            .child(self.render_filter_pill(
                                "filter-untranslated",
                                "summary.filter.untranslated",
                                SummaryFilter::Untranslated,
                                t(keys::SUMMARY_FILTER_UNTRANSLATED),
                                t(keys::TOOLTIP_SUMMARY_FILTER_UNTRANSLATED),
                                Some(summary.total_untranslated),
                                cx,
                            ))
                            .child(self.render_filter_pill(
                                "filter-protected",
                                "summary.filter.protected",
                                SummaryFilter::Protected,
                                t(keys::SUMMARY_FILTER_PROTECTED),
                                t(keys::TOOLTIP_SUMMARY_FILTER_PROTECTED),
                                Some(summary.total_protected),
                                cx,
                            ))
                            .child(self.render_filter_pill(
                                "filter-duplicates",
                                "summary.filter.duplicates",
                                SummaryFilter::Duplicates,
                                t(keys::SUMMARY_FILTER_DUPLICATES),
                                t(keys::TOOLTIP_SUMMARY_FILTER_DUPLICATES),
                                Some(summary.total_duplicate_keys),
                                cx,
                            ))
                            .child(self.render_filter_pill(
                                "filter-extra",
                                "summary.filter.extra",
                                SummaryFilter::Extra,
                                t(keys::SUMMARY_FILTER_EXTRA),
                                t(keys::TOOLTIP_SUMMARY_FILTER_EXTRA),
                                Some(summary.total_extra_keys),
                                cx,
                            ))
                            .child(self.render_filter_pill(
                                "filter-translated",
                                "summary.filter.translated",
                                SummaryFilter::Translated,
                                t(keys::SUMMARY_FILTER_TRANSLATED),
                                t(keys::TOOLTIP_SUMMARY_FILTER_TRANSLATED),
                                None,
                                cx,
                            )),
                    )
                    .into_any_element()
            }
            SummaryRow::DuplicatesHeading { count } => h_flex()
                .w_full()
                .pb_1p5()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().danger)
                        .child(t(keys::SUMMARY_DUPLICATES_HEADING)),
                )
                .child(status_chip(count.to_string(), cx.theme().danger, cx))
                .into_any_element(),
            SummaryRow::DuplicateItem {
                dup_ix,
                is_first,
                is_last,
            } => {
                let Some(dup) = summary.duplicates.get(dup_ix) else {
                    return div().into_any_element();
                };
                div()
                    .w_full()
                    .when(is_last && !is_very_last, |d| d.pb_5())
                    .child(self.render_duplicate_row(dup_ix, dup, is_first, is_last, cx))
                    .into_any_element()
            }
            SummaryRow::ExtrasHeading { count } => h_flex()
                .w_full()
                .pb_1p5()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().warning)
                        .child(t(keys::SUMMARY_EXTRA_HEADING)),
                )
                .child(status_chip(count.to_string(), cx.theme().warning, cx))
                .into_any_element(),
            SummaryRow::ExtraItem {
                extra_ix,
                is_first,
                is_last,
            } => {
                let Some(extra) = summary.extra_items.get(extra_ix) else {
                    return div().into_any_element();
                };
                div()
                    .w_full()
                    .when(is_last && !is_very_last, |d| d.pb_5())
                    .child(self.render_extra_row(extra_ix, extra, is_first, is_last, cx))
                    .into_any_element()
            }
            SummaryRow::MessagesHeading { shown, total } => h_flex()
                .w_full()
                .pb_1p5()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::SUMMARY_ITEMS_HEADING)),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(cx.theme().muted_foreground)
                        .child(tf(
                            keys::SUMMARY_ITEMS_COUNT,
                            &[("shown", shown.into()), ("total", total.into())],
                        )),
                )
                .into_any_element(),
            SummaryRow::MessagesEmpty { no_source_messages } => div()
                .w_full()
                .px_3()
                .py_4()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(if no_source_messages {
                    if self.workspace_agg.is_some() {
                        t(keys::SUMMARY_WORKSPACE_NO_MESSAGES)
                    } else {
                        tf(
                            keys::SUMMARY_ITEMS_EMPTY,
                            &[("locale", summary.source_locale.as_str().into())],
                        )
                    }
                } else {
                    t(keys::SUMMARY_ITEMS_NO_MATCH)
                })
                .into_any_element(),
            SummaryRow::ProjectGroupHeading {
                group_ix,
                shown,
                total,
                is_first_group,
            } => self.render_project_group_heading(group_ix, shown, total, is_first_group, cx),
            SummaryRow::MessageItem {
                item_ix,
                is_first,
                is_last,
                is_group_end,
            } => {
                let Some(item) = summary.items.get(item_ix) else {
                    return div().into_any_element();
                };
                div()
                    .w_full()
                    .when(is_group_end && !is_very_last, |d| d.pb_4())
                    .child(self.render_item_row(item_ix, item, is_first, is_last, cx))
                    .into_any_element()
            }
        };

        div()
            .w_full()
            .px_5()
            .when(is_very_last, |d| d.pb_5())
            .child(inner)
            .into_any_element()
    }

    fn render_header_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_compiling = self.compile_status == CompileStatus::Compiling;
        let is_workspace = self.workspace_agg.is_some();

        let left = if let Some(agg) = self.workspace_agg.as_ref() {
            let projects_badge = tf(
                keys::SUMMARY_WORKSPACE_PROJECTS_COUNT,
                &[("count", agg.project_count.into())],
            );
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(IconName::Boxes)
                        .size_4()
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_base()
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(SharedString::from(self.project_name.clone())),
                )
                .child(Tag::secondary().small().outline().child(projects_badge))
        } else {
            let format_label = source_format_label(self.source_format);
            let source_badge = tf(
                keys::SUMMARY_SOURCE_LOCALE_BADGE,
                &[("locale", self.source_locale.as_str().into())],
            );
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(IconName::Languages)
                        .size_4()
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_base()
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(SharedString::from(self.project_name.clone())),
                )
                .child(Tag::secondary().small().outline().child(format_label))
                .child(Tag::secondary().small().outline().child(source_badge))
        };

        let config_tip = if is_workspace {
            t(keys::TOOLTIP_SUMMARY_WORKSPACE_CONFIG)
        } else {
            t(keys::TOOLTIP_SUMMARY_PROJECT_CONFIG)
        };
        let config_a11y_id = if is_workspace {
            "summary.workspace.configuration"
        } else {
            "summary.project.configuration"
        };

        let right = h_flex()
            .items_center()
            .gap_2()
            .when(is_compiling, |row| {
                row.child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(Spinner::new().xsmall().color(cx.theme().primary))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t(keys::STATUS_COMPILING)),
                        ),
                )
            })
            .child(with_tooltip(
                "summary-config-tip",
                config_tip,
                Button::new("summary-config-btn")
                    .accessibility_id(config_a11y_id)
                    .accessibility_label(t(keys::SUMMARY_WORKSPACE_CONFIG_BTN))
                    .small()
                    .outline()
                    .icon(IconName::FileCog)
                    .label(t(keys::SUMMARY_WORKSPACE_CONFIG_BTN))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if is_workspace {
                            cx.emit(ProjectSummaryEvent::OpenWorkspaceConfig);
                        } else {
                            cx.emit(ProjectSummaryEvent::OpenConfig);
                        }
                    })),
            ));

        h_flex()
            .w_full()
            .pt_5()
            .pb_5()
            .items_center()
            .justify_between()
            .gap_2()
            .flex_wrap()
            .child(left)
            .child(right)
            .into_any_element()
    }

    fn render_project_group_heading(
        &self,
        group_ix: usize,
        shown: usize,
        total: usize,
        is_first_group: bool,
        cx: &App,
    ) -> AnyElement {
        let Some(group) = self
            .workspace_agg
            .as_ref()
            .and_then(|a| a.groups.get(group_ix))
        else {
            return div().into_any_element();
        };
        let format_label = source_format_label(group.source_format);
        let source_badge = tf(
            keys::SUMMARY_SOURCE_LOCALE_BADGE,
            &[("locale", group.source_locale.as_str().into())],
        );

        h_flex()
            .w_full()
            .when(!is_first_group, |d| d.pt_1())
            .pb_1p5()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::Languages)
                            .size_3p5()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(SharedString::from(group.project_name.clone())),
                    )
                    .child(Tag::secondary().small().outline().child(format_label))
                    .when(!group.source_locale.is_empty(), |row| {
                        row.child(Tag::secondary().small().outline().child(source_badge))
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        keys::SUMMARY_ITEMS_COUNT,
                        &[("shown", shown.into()), ("total", total.into())],
                    )),
            )
            .into_any_element()
    }
}

fn aggregate_compile_status(slices: &[WorkspaceProjectSlice]) -> CompileStatus {
    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;
    let mut any_compiling = false;
    let mut any_dirty = false;
    let mut any_needs_setup = false;

    for slice in slices {
        match slice.compile_status {
            CompileStatus::Errors(n) => total_errors += n,
            CompileStatus::Warnings(n) => total_warnings += n,
            CompileStatus::Compiling => any_compiling = true,
            CompileStatus::Dirty => any_dirty = true,
            CompileStatus::NeedsSetup => any_needs_setup = true,
            CompileStatus::UpToDate | CompileStatus::NoProject => {}
        }
    }

    if any_compiling {
        CompileStatus::Compiling
    } else if total_errors > 0 {
        CompileStatus::Errors(total_errors)
    } else if total_warnings > 0 {
        CompileStatus::Warnings(total_warnings)
    } else if any_dirty {
        CompileStatus::Dirty
    } else if any_needs_setup {
        CompileStatus::NeedsSetup
    } else if slices.is_empty() {
        CompileStatus::NoProject
    } else {
        CompileStatus::UpToDate
    }
}

fn merge_locale_summary(
    by_locale: &mut BTreeMap<String, LocaleStatusSummary>,
    loc: &LocaleStatusSummary,
) {
    let entry = by_locale
        .entry(loc.locale.clone())
        .or_insert_with(|| LocaleStatusSummary {
            locale: loc.locale.clone(),
            is_source: loc.is_source,
            total_source_keys: 0,
            translated_count: 0,
            protected_count: 0,
            untranslated_count: 0,
            missing_count: 0,
            duplicate_count: 0,
            extra_count: 0,
            missing_keys: Vec::new(),
            untranslated_keys: Vec::new(),
            duplicate_keys: Vec::new(),
            extra_keys: Vec::new(),
        });
    // If a locale is a target locale in any member project, show it in the breakdown.
    if !loc.is_source {
        entry.is_source = false;
    }
    entry.total_source_keys += loc.total_source_keys;
    entry.translated_count += loc.translated_count;
    entry.protected_count += loc.protected_count;
    entry.untranslated_count += loc.untranslated_count;
    entry.missing_count += loc.missing_count;
    entry.duplicate_count += loc.duplicate_count;
    entry.extra_count += loc.extra_count;
    entry.missing_keys.extend(loc.missing_keys.iter().cloned());
    entry
        .untranslated_keys
        .extend(loc.untranslated_keys.iter().cloned());
    entry
        .duplicate_keys
        .extend(loc.duplicate_keys.iter().cloned());
    entry.extra_keys.extend(loc.extra_keys.iter().cloned());
}

fn aggregate_workspace_slices(
    slices: &[WorkspaceProjectSlice],
) -> (Option<ProjectStatusSummary>, Option<WorkspaceAggregation>) {
    let any_loaded = slices.iter().any(|s| s.summary.is_some());
    if !any_loaded && !slices.is_empty() {
        return (None, None);
    }

    let mut total_messages = 0usize;
    let mut total_translated = 0usize;
    let mut total_protected = 0usize;
    let mut total_missing_keys = 0usize;
    let mut total_untranslated = 0usize;
    let mut total_duplicate_keys = 0usize;
    let mut total_extra_keys = 0usize;
    let mut total_target_slots = 0usize;
    let mut locales_map: BTreeMap<String, LocaleStatusSummary> = BTreeMap::new();
    let mut target_locales_set: Vec<String> = Vec::new();
    let mut items = Vec::new();
    let mut extra_items = Vec::new();
    let mut duplicates = Vec::new();
    let mut groups = Vec::with_capacity(slices.len());
    let mut item_group_ix = Vec::new();
    let mut dup_group_ix = Vec::new();
    let mut extra_group_ix = Vec::new();

    for slice in slices {
        let group_ix = groups.len();
        let item_start = items.len();
        if let Some(ref s) = slice.summary {
            total_messages += s.total_messages;
            total_translated += s.total_translated;
            total_protected += s.total_protected;
            total_missing_keys += s.total_missing_keys;
            total_untranslated += s.total_untranslated;
            total_duplicate_keys += s.total_duplicate_keys;
            total_extra_keys += s.total_extra_keys;
            total_target_slots += s.total_messages * s.target_locales.len();
            for tl in &s.target_locales {
                if !target_locales_set.contains(tl) {
                    target_locales_set.push(tl.clone());
                }
            }
            for loc in &s.locales {
                merge_locale_summary(&mut locales_map, loc);
            }
            item_group_ix.resize(items.len() + s.items.len(), group_ix);
            items.extend(s.items.iter().cloned());
            dup_group_ix.resize(duplicates.len() + s.duplicates.len(), group_ix);
            duplicates.extend(s.duplicates.iter().cloned());
            extra_group_ix.resize(extra_items.len() + s.extra_items.len(), group_ix);
            extra_items.extend(s.extra_items.iter().cloned());
        }
        let item_end = items.len();
        groups.push(WorkspaceProjectGroup {
            project_ix: slice.project_ix,
            project_name: slice.project_name.clone(),
            project_root: slice.project_root.clone(),
            source_format: slice.source_format,
            source_locale: slice.source_locale.clone(),
            item_range: item_start..item_end,
        });
    }

    let overall_completion_pct = ((total_translated + total_protected) * 100)
        .checked_div(total_target_slots)
        .map(|p| p.min(100) as u8);

    let summary = ProjectStatusSummary {
        source_locale: String::new(),
        target_locales: target_locales_set,
        total_messages,
        total_translated,
        total_protected,
        total_missing_keys,
        total_untranslated,
        total_duplicate_keys,
        total_extra_keys,
        locales: locales_map.into_values().collect(),
        items,
        extra_items,
        duplicates,
    };
    let agg = WorkspaceAggregation {
        project_count: slices.len(),
        overall_completion_pct,
        groups,
        item_group_ix,
        dup_group_ix,
        extra_group_ix,
    };
    (Some(summary), Some(agg))
}

struct BuiltSummaryRows {
    rows: Vec<SummaryRow>,
    visible_locales: Vec<usize>,
    issues_count: usize,
}

fn contains_ascii_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    let hay = haystack.as_bytes();
    let ned = needle_lower.as_bytes();
    if ned.len() > hay.len() {
        return false;
    }
    hay.windows(ned.len()).any(|window| {
        window
            .iter()
            .zip(ned)
            .all(|(h, n)| h.to_ascii_lowercase() == *n)
    })
}

fn item_matches_filters(
    item: &MessageStatusEntry,
    source_locale: &str,
    filter: SummaryFilter,
    locale_filter: Option<&str>,
    query_lower: &str,
) -> bool {
    if !query_lower.is_empty()
        && !contains_ascii_ignore_case(&item.key, query_lower)
        && !contains_ascii_ignore_case(&item.source_preview, query_lower)
    {
        return false;
    }

    let source_dup =
        locale_filter.is_none_or(|l| l == source_locale) && !item.source_duplicates.is_empty();

    let check_locales = |pred: &dyn Fn(&polyglot_lib::LocaleItemStatus) -> bool| -> bool {
        if let Some(loc) = locale_filter {
            item.locales.get(loc).is_some_and(pred)
        } else {
            item.locales.values().any(pred)
        }
    };

    match filter {
        SummaryFilter::All => true,
        SummaryFilter::Extra => false,
        SummaryFilter::Issues => {
            source_dup
                || check_locales(&|s| {
                    s.state.is_missing() || s.state.is_untranslated() || !s.duplicates.is_empty()
                })
        }
        SummaryFilter::Missing => check_locales(&|s| s.state.is_missing()),
        SummaryFilter::Untranslated => check_locales(&|s| s.state.is_untranslated()),
        SummaryFilter::Protected => item.is_protected || check_locales(&|s| s.state.is_protected()),
        SummaryFilter::Duplicates => source_dup || check_locales(&|s| !s.duplicates.is_empty()),
        SummaryFilter::Translated => {
            if source_dup {
                return false;
            }
            if let Some(loc) = locale_filter {
                item.locales
                    .get(loc)
                    .is_some_and(|s| s.state.is_translated() && s.duplicates.is_empty())
            } else {
                !item.locales.is_empty()
                    && item
                        .locales
                        .values()
                        .all(|s| s.state.is_translated() && s.duplicates.is_empty())
            }
        }
    }
}

fn extra_matches_filters(
    extra: &ExtraKeyEntry,
    filter: SummaryFilter,
    locale_filter: Option<&str>,
    query_lower: &str,
) -> bool {
    if !matches!(
        filter,
        SummaryFilter::All | SummaryFilter::Issues | SummaryFilter::Extra
    ) {
        return false;
    }
    if let Some(loc) = locale_filter
        && extra.locale != loc
    {
        return false;
    }
    query_lower.is_empty()
        || contains_ascii_ignore_case(&extra.key, query_lower)
        || contains_ascii_ignore_case(&extra.preview, query_lower)
        || contains_ascii_ignore_case(&extra.locale, query_lower)
}

fn duplicate_matches_filters(
    dup: &DuplicateKeyOccurrence,
    filter: SummaryFilter,
    locale_filter: Option<&str>,
    query_lower: &str,
) -> bool {
    if !matches!(
        filter,
        SummaryFilter::All | SummaryFilter::Issues | SummaryFilter::Duplicates
    ) {
        return false;
    }
    if let Some(loc) = locale_filter
        && dup.locale != loc
    {
        return false;
    }
    query_lower.is_empty()
        || contains_ascii_ignore_case(&dup.key, query_lower)
        || contains_ascii_ignore_case(&dup.locale, query_lower)
}

#[cfg(test)]
fn build_summary_rows(
    summary: &ProjectStatusSummary,
    source_locale: &str,
    filter: SummaryFilter,
    locale_filter: Option<&str>,
    search_query: &str,
) -> BuiltSummaryRows {
    build_summary_rows_with_groups(
        summary,
        source_locale,
        &[],
        filter,
        locale_filter,
        search_query,
    )
}

fn push_grouped_message_rows(
    rows: &mut Vec<SummaryRow>,
    summary: &ProjectStatusSummary,
    groups: &[WorkspaceProjectGroup],
    filter: SummaryFilter,
    locale_filter: Option<&str>,
    query_lower: &str,
) {
    let mut per_group: Vec<(usize, Vec<usize>, usize)> = Vec::with_capacity(groups.len());
    let mut total_shown = 0usize;
    for (group_ix, group) in groups.iter().enumerate() {
        let group_matches_name =
            !query_lower.is_empty() && contains_ascii_ignore_case(&group.project_name, query_lower);
        let item_query = if group_matches_name { "" } else { query_lower };
        let matching: Vec<usize> = group
            .item_range
            .clone()
            .filter(|&ix| {
                summary.items.get(ix).is_some_and(|item| {
                    item_matches_filters(
                        item,
                        &group.source_locale,
                        filter,
                        locale_filter,
                        item_query,
                    )
                })
            })
            .collect();
        total_shown += matching.len();
        per_group.push((group_ix, matching, group.item_range.len()));
    }

    rows.push(SummaryRow::MessagesHeading {
        shown: total_shown,
        total: summary.total_messages,
    });
    if summary.items.is_empty() {
        rows.push(SummaryRow::MessagesEmpty {
            no_source_messages: true,
        });
        return;
    }
    if total_shown == 0 {
        rows.push(SummaryRow::MessagesEmpty {
            no_source_messages: false,
        });
        return;
    }

    let mut is_first_group = true;
    for (group_ix, matching, group_total) in per_group {
        if matching.is_empty() {
            continue;
        }
        let len = matching.len();
        rows.push(SummaryRow::ProjectGroupHeading {
            group_ix,
            shown: len,
            total: group_total,
            is_first_group,
        });
        is_first_group = false;
        for (pos, item_ix) in matching.into_iter().enumerate() {
            let is_last = pos + 1 == len;
            rows.push(SummaryRow::MessageItem {
                item_ix,
                is_first: pos == 0,
                is_last,
                is_group_end: is_last,
            });
        }
    }
}

fn push_flat_message_rows(
    rows: &mut Vec<SummaryRow>,
    summary: &ProjectStatusSummary,
    source_locale: &str,
    filter: SummaryFilter,
    locale_filter: Option<&str>,
    query_lower: &str,
) {
    let item_indices: Vec<usize> = summary
        .items
        .iter()
        .enumerate()
        .filter_map(|(ix, item)| {
            item_matches_filters(item, source_locale, filter, locale_filter, query_lower)
                .then_some(ix)
        })
        .collect();
    let shown = item_indices.len();
    rows.push(SummaryRow::MessagesHeading {
        shown,
        total: summary.total_messages,
    });
    if summary.items.is_empty() {
        rows.push(SummaryRow::MessagesEmpty {
            no_source_messages: true,
        });
        return;
    }
    if item_indices.is_empty() {
        rows.push(SummaryRow::MessagesEmpty {
            no_source_messages: false,
        });
        return;
    }
    let len = item_indices.len();
    for (pos, item_ix) in item_indices.into_iter().enumerate() {
        rows.push(SummaryRow::MessageItem {
            item_ix,
            is_first: pos == 0,
            is_last: pos + 1 == len,
            is_group_end: false,
        });
    }
}

fn build_summary_rows_with_groups(
    summary: &ProjectStatusSummary,
    source_locale: &str,
    groups: &[WorkspaceProjectGroup],
    filter: SummaryFilter,
    locale_filter: Option<&str>,
    search_query: &str,
) -> BuiltSummaryRows {
    let query_lower = search_query.trim().to_ascii_lowercase();

    let visible_locales: Vec<usize> = summary
        .locales
        .iter()
        .enumerate()
        .filter_map(|(ix, l)| (!l.is_source || l.duplicate_count > 0).then_some(ix))
        .collect();

    let issues_count =
        summary.items.iter().filter(|i| i.has_issues()).count() + summary.total_extra_keys;

    let dup_indices: Vec<usize> = summary
        .duplicates
        .iter()
        .enumerate()
        .filter_map(|(ix, d)| {
            duplicate_matches_filters(d, filter, locale_filter, &query_lower).then_some(ix)
        })
        .collect();

    let extra_indices: Vec<usize> = summary
        .extra_items
        .iter()
        .enumerate()
        .filter_map(|(ix, e)| {
            extra_matches_filters(e, filter, locale_filter, &query_lower).then_some(ix)
        })
        .collect();

    let mut rows = Vec::with_capacity(
        PREFIX_ROW_COUNT
            + dup_indices.len()
            + extra_indices.len()
            + summary.items.len()
            + groups.len()
            + 4,
    );
    rows.push(SummaryRow::Header);
    rows.push(SummaryRow::StatsStrip);
    rows.push(SummaryRow::LocalesSection);
    rows.push(SummaryRow::FilterToolbar);

    if !dup_indices.is_empty() {
        let len = dup_indices.len();
        rows.push(SummaryRow::DuplicatesHeading { count: len });
        for (pos, dup_ix) in dup_indices.into_iter().enumerate() {
            rows.push(SummaryRow::DuplicateItem {
                dup_ix,
                is_first: pos == 0,
                is_last: pos + 1 == len,
            });
        }
    }

    if !extra_indices.is_empty() {
        let len = extra_indices.len();
        rows.push(SummaryRow::ExtrasHeading { count: len });
        for (pos, extra_ix) in extra_indices.into_iter().enumerate() {
            rows.push(SummaryRow::ExtraItem {
                extra_ix,
                is_first: pos == 0,
                is_last: pos + 1 == len,
            });
        }
    }

    if filter != SummaryFilter::Extra {
        if !groups.is_empty() {
            push_grouped_message_rows(
                &mut rows,
                summary,
                groups,
                filter,
                locale_filter,
                &query_lower,
            );
        } else {
            push_flat_message_rows(
                &mut rows,
                summary,
                source_locale,
                filter,
                locale_filter,
                &query_lower,
            );
        }
    }

    BuiltSummaryRows {
        rows,
        visible_locales,
        issues_count,
    }
}

fn status_chip(label: String, color: gpui_kit::Hsla, cx: &App) -> impl IntoElement {
    div()
        .px_1p5()
        .py(px(1.))
        .rounded(cx.theme().radius * 0.75)
        .border_1()
        .border_color(color.opacity(0.4))
        .bg(color.opacity(0.12))
        .text_xs()
        .font_medium()
        .text_color(color)
        .child(SharedString::from(label))
}

impl Render for ProjectSummaryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.summary.is_none() {
            return v_flex()
                .id("project-summary-loading")
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(cx.theme().background)
                .child(Spinner::new().small().color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::SUMMARY_LOADING)),
                )
                .into_any_element();
        }

        let view = cx.entity().clone();
        div()
            .id("project-summary-scroll")
            .accessibility_id("summary.scroll")
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .child(
                list(self.list_state.clone(), move |ix, window, cx| {
                    view.update(cx, |this, cx| this.render_virtual_row(ix, window, cx))
                })
                .size_full(),
            )
            .vertical_scrollbar(&self.list_state)
            .into_any_element()
    }
}

/// Resolves a [`SpanInfo`] file path against `project_root`, handling absolute paths,
/// project-relative paths, and already-prefixed relative paths (e.g. workspace members
/// opened from a relative path).
pub fn resolve_span_path(project_root: &Path, span: &SpanInfo) -> Option<PathBuf> {
    let file = span.file.as_ref()?;
    if file.is_absolute() {
        return Some(file.clone());
    }
    let joined = project_root.join(file);
    if joined.is_file() {
        return Some(joined);
    }
    if file.is_file() {
        return Some(file.clone());
    }
    Some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use polyglot_lib::LocaleItemStatus;

    fn sample_span(line: usize) -> SpanInfo {
        SpanInfo {
            file: Some(PathBuf::from("locales/en/ui.mf2")),
            line: Some(line),
            column: Some(1),
        }
    }

    fn make_item(key: &str, preview: &str, fr_state: LocaleItemState) -> MessageStatusEntry {
        let is_protected = fr_state.is_protected();
        let mut entry = MessageStatusEntry {
            key: key.to_string(),
            source_hash: 0,
            source_preview: preview.to_string(),
            source_span: sample_span(1),
            is_protected,
            source_duplicates: Vec::new(),
            locales: Default::default(),
        };
        entry.locales.insert(
            "fr".to_string(),
            LocaleItemStatus {
                state: fr_state,
                duplicates: Vec::new(),
            },
        );
        entry
    }

    fn sample_summary() -> ProjectStatusSummary {
        let items = vec![
            make_item(
                "welcome",
                "Hello world",
                LocaleItemState::Translated {
                    hash: 1,
                    span: sample_span(1),
                },
            ),
            make_item(
                "goodbye",
                "Goodbye",
                LocaleItemState::Untranslated {
                    hash: 0,
                    span: sample_span(2),
                },
            ),
            make_item("missing_key", "Missing text", LocaleItemState::Missing),
        ];
        ProjectStatusSummary {
            source_locale: "en".to_string(),
            target_locales: vec!["fr".to_string()],
            total_messages: items.len(),
            total_translated: 1,
            total_protected: 0,
            total_missing_keys: 1,
            total_untranslated: 1,
            total_duplicate_keys: 1,
            total_extra_keys: 1,
            locales: vec![
                LocaleStatusSummary {
                    locale: "en".to_string(),
                    is_source: true,
                    total_source_keys: 3,
                    translated_count: 3,
                    protected_count: 0,
                    untranslated_count: 0,
                    missing_count: 0,
                    duplicate_count: 0,
                    extra_count: 0,
                    missing_keys: Vec::new(),
                    untranslated_keys: Vec::new(),
                    duplicate_keys: Vec::new(),
                    extra_keys: Vec::new(),
                },
                LocaleStatusSummary {
                    locale: "fr".to_string(),
                    is_source: false,
                    total_source_keys: 3,
                    translated_count: 1,
                    protected_count: 0,
                    untranslated_count: 1,
                    missing_count: 1,
                    duplicate_count: 1,
                    extra_count: 1,
                    missing_keys: vec!["missing_key".to_string()],
                    untranslated_keys: vec!["goodbye".to_string()],
                    duplicate_keys: Vec::new(),
                    extra_keys: Vec::new(),
                },
            ],
            items,
            extra_items: vec![ExtraKeyEntry {
                locale: "fr".to_string(),
                key: "orphan_key".to_string(),
                preview: "Old text".to_string(),
                hash: 42,
                span: sample_span(9),
            }],
            duplicates: vec![DuplicateKeyOccurrence {
                locale: "fr".to_string(),
                key: "goodbye".to_string(),
                first_span: sample_span(2),
                duplicate_span: sample_span(12),
            }],
        }
    }

    #[test]
    fn build_summary_rows_all_filter_has_prefix_and_section_boundaries() {
        let summary = sample_summary();
        let built = build_summary_rows(&summary, "en", SummaryFilter::All, None, "");

        assert_eq!(built.visible_locales, vec![1]);
        assert_eq!(built.issues_count, 3); // 2 items with issues + 1 extra
        assert_eq!(
            built.rows,
            vec![
                SummaryRow::Header,
                SummaryRow::StatsStrip,
                SummaryRow::LocalesSection,
                SummaryRow::FilterToolbar,
                SummaryRow::DuplicatesHeading { count: 1 },
                SummaryRow::DuplicateItem {
                    dup_ix: 0,
                    is_first: true,
                    is_last: true,
                },
                SummaryRow::ExtrasHeading { count: 1 },
                SummaryRow::ExtraItem {
                    extra_ix: 0,
                    is_first: true,
                    is_last: true,
                },
                SummaryRow::MessagesHeading { shown: 3, total: 3 },
                SummaryRow::MessageItem {
                    item_ix: 0,
                    is_first: true,
                    is_last: false,
                    is_group_end: false,
                },
                SummaryRow::MessageItem {
                    item_ix: 1,
                    is_first: false,
                    is_last: false,
                    is_group_end: false,
                },
                SummaryRow::MessageItem {
                    item_ix: 2,
                    is_first: false,
                    is_last: true,
                    is_group_end: false,
                },
            ]
        );
    }

    #[test]
    fn build_summary_rows_respects_filters_and_case_insensitive_search() {
        let summary = sample_summary();

        let missing = build_summary_rows(&summary, "en", SummaryFilter::Missing, None, "");
        assert_eq!(
            &missing.rows[PREFIX_ROW_COUNT..],
            &[
                SummaryRow::MessagesHeading { shown: 1, total: 3 },
                SummaryRow::MessageItem {
                    item_ix: 2,
                    is_first: true,
                    is_last: true,
                    is_group_end: false,
                },
            ]
        );

        let extra_only = build_summary_rows(&summary, "en", SummaryFilter::Extra, None, "");
        assert_eq!(
            &extra_only.rows[PREFIX_ROW_COUNT..],
            &[
                SummaryRow::ExtrasHeading { count: 1 },
                SummaryRow::ExtraItem {
                    extra_ix: 0,
                    is_first: true,
                    is_last: true,
                },
            ]
        );

        let search_hit = build_summary_rows(&summary, "en", SummaryFilter::All, None, "HELLO");
        assert_eq!(
            &search_hit.rows[PREFIX_ROW_COUNT..],
            &[
                SummaryRow::MessagesHeading { shown: 1, total: 3 },
                SummaryRow::MessageItem {
                    item_ix: 0,
                    is_first: true,
                    is_last: true,
                    is_group_end: false,
                },
            ]
        );

        let search_miss =
            build_summary_rows(&summary, "en", SummaryFilter::All, None, "no_such_key");
        assert_eq!(
            &search_miss.rows[PREFIX_ROW_COUNT..],
            &[
                SummaryRow::MessagesHeading { shown: 0, total: 3 },
                SummaryRow::MessagesEmpty {
                    no_source_messages: false,
                },
            ]
        );
    }

    #[test]
    fn build_summary_rows_handles_large_dataset() {
        let items: Vec<MessageStatusEntry> = (0..1000)
            .map(|i| {
                make_item(
                    &format!("key_{i:04}"),
                    &format!("Message number {i}"),
                    LocaleItemState::Untranslated {
                        hash: 0,
                        span: sample_span(i + 1),
                    },
                )
            })
            .collect();
        let summary = ProjectStatusSummary {
            source_locale: "en".to_string(),
            target_locales: vec!["fr".to_string()],
            total_messages: items.len(),
            total_translated: 0,
            total_protected: 0,
            total_missing_keys: 0,
            total_untranslated: items.len(),
            total_duplicate_keys: 0,
            total_extra_keys: 0,
            locales: Vec::new(),
            items,
            extra_items: Vec::new(),
            duplicates: Vec::new(),
        };

        let built = build_summary_rows(&summary, "en", SummaryFilter::All, None, "");
        // 4 prefix + 1 MessagesHeading + 1000 MessageItems
        assert_eq!(built.rows.len(), 1005);
        assert_eq!(
            built.rows[5],
            SummaryRow::MessageItem {
                item_ix: 0,
                is_first: true,
                is_last: false,
                is_group_end: false,
            }
        );
        assert_eq!(
            built.rows[1004],
            SummaryRow::MessageItem {
                item_ix: 999,
                is_first: false,
                is_last: true,
                is_group_end: false,
            }
        );
    }

    #[test]
    fn resolve_span_path_handles_absolute_project_relative_and_prefixed_relative_paths() {
        let base =
            std::env::temp_dir().join(format!("polyglot-resolve-span-test-{}", std::process::id()));
        let member_root = base.join("crates/polyglot-gui");
        let file_path = member_root.join("locales/en/ui.mf2");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(&file_path, "hello = Hello\n").unwrap();

        // 1. Absolute path
        let abs_span = SpanInfo {
            file: Some(file_path.clone()),
            line: Some(1),
            column: Some(1),
        };
        assert_eq!(
            resolve_span_path(&member_root, &abs_span).as_deref(),
            Some(file_path.as_path())
        );

        // 2. Project-relative path
        let rel_span = SpanInfo {
            file: Some(PathBuf::from("locales/en/ui.mf2")),
            line: Some(1),
            column: Some(1),
        };
        assert_eq!(
            resolve_span_path(&member_root, &rel_span).as_deref(),
            Some(file_path.as_path())
        );

        // 3. Relative path that already includes the relative member root (existing on disk)
        let rel_to_crate = PathBuf::from("locales/en/ui.mf2");
        if rel_to_crate.is_file() {
            let already_prefixed = SpanInfo {
                file: Some(rel_to_crate.clone()),
                line: Some(1),
                column: Some(1),
            };
            let resolved =
                resolve_span_path(Path::new("crates/polyglot-gui"), &already_prefixed).unwrap();
            assert_eq!(resolved, rel_to_crate);
            assert!(resolved.is_file());
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn aggregate_workspace_slices_sums_stats_and_groups_messages_by_project() {
        let mut proj_a_summary = sample_summary();
        proj_a_summary.total_messages = 3;
        proj_a_summary.total_translated = 1;
        proj_a_summary.total_missing_keys = 1;
        proj_a_summary.total_untranslated = 1;

        // Second project with 2 messages and NO target locales (like polyglot-cli)
        let proj_b_summary = ProjectStatusSummary {
            source_locale: "en".to_string(),
            target_locales: Vec::new(),
            total_messages: 2,
            total_translated: 0,
            total_protected: 0,
            total_missing_keys: 0,
            total_untranslated: 0,
            total_duplicate_keys: 0,
            total_extra_keys: 0,
            locales: vec![LocaleStatusSummary {
                locale: "en".to_string(),
                is_source: true,
                total_source_keys: 2,
                translated_count: 2,
                protected_count: 0,
                untranslated_count: 0,
                missing_count: 0,
                duplicate_count: 0,
                extra_count: 0,
                missing_keys: Vec::new(),
                untranslated_keys: Vec::new(),
                duplicate_keys: Vec::new(),
                extra_keys: Vec::new(),
            }],
            items: vec![
                MessageStatusEntry {
                    key: "cli_help".to_string(),
                    source_preview: "Show help".to_string(),
                    source_hash: 0,
                    source_span: SpanInfo {
                        file: Some(PathBuf::from("/ws/cli/locales/en/cli.mf2")),
                        line: Some(1),
                        column: Some(1),
                    },
                    is_protected: false,
                    source_duplicates: Vec::new(),
                    locales: Default::default(),
                },
                MessageStatusEntry {
                    key: "cli_version".to_string(),
                    source_preview: "Show version".to_string(),
                    source_hash: 0,
                    source_span: SpanInfo {
                        file: Some(PathBuf::from("/ws/cli/locales/en/cli.mf2")),
                        line: Some(2),
                        column: Some(1),
                    },
                    is_protected: false,
                    source_duplicates: Vec::new(),
                    locales: Default::default(),
                },
            ],
            extra_items: Vec::new(),
            duplicates: Vec::new(),
        };

        let slices = vec![
            WorkspaceProjectSlice {
                project_ix: 0,
                project_name: "Website".to_string(),
                project_root: PathBuf::from("/ws/website"),
                source_format: SourceFormat::IcuV2,
                source_locale: "en".to_string(),
                target_count: 2,
                compile_status: CompileStatus::UpToDate,
                summary: Some(proj_a_summary),
            },
            WorkspaceProjectSlice {
                project_ix: 1,
                project_name: "CLI".to_string(),
                project_root: PathBuf::from("/ws/cli"),
                source_format: SourceFormat::IcuV2,
                source_locale: "en".to_string(),
                target_count: 1,
                compile_status: CompileStatus::Warnings(1),
                summary: Some(proj_b_summary),
            },
        ];

        assert_eq!(
            aggregate_compile_status(&slices),
            CompileStatus::Warnings(1)
        );

        let (summary, agg) = aggregate_workspace_slices(&slices);
        let summary = summary.unwrap();
        let agg = agg.unwrap();

        assert_eq!(summary.total_messages, 5);
        assert_eq!(summary.total_translated, 1);
        assert_eq!(summary.total_missing_keys, 1);
        assert_eq!(summary.total_untranslated, 1);
        // 1 translated out of 3*1 + 2*0 = 3 target slots -> 33%
        assert_eq!(agg.overall_completion_pct, Some(33));
        assert_eq!(agg.groups.len(), 2);
        assert_eq!(agg.item_group_ix, vec![0, 0, 0, 1, 1]);

        let built =
            build_summary_rows_with_groups(&summary, "", &agg.groups, SummaryFilter::All, None, "");
        // Should contain a ProjectGroupHeading for Website (3 of 3) and CLI (2 of 2)
        assert!(built.rows.contains(&SummaryRow::ProjectGroupHeading {
            group_ix: 0,
            shown: 3,
            total: 3,
            is_first_group: true,
        }));
        assert!(built.rows.contains(&SummaryRow::ProjectGroupHeading {
            group_ix: 1,
            shown: 2,
            total: 2,
            is_first_group: false,
        }));

        // Searching by project name ("cli") shows only the CLI group
        let filtered = build_summary_rows_with_groups(
            &summary,
            "",
            &agg.groups,
            SummaryFilter::All,
            None,
            "cli",
        );
        assert!(
            !filtered
                .rows
                .iter()
                .any(|r| matches!(r, SummaryRow::ProjectGroupHeading { group_ix: 0, .. }))
        );
        assert!(filtered.rows.contains(&SummaryRow::ProjectGroupHeading {
            group_ix: 1,
            shown: 2,
            total: 2,
            is_first_group: true,
        }));
    }

    #[test]
    fn protected_filter_isolates_protected_items_and_excludes_from_issues_and_untranslated() {
        let mut summary = sample_summary();
        summary.items.push(make_item(
            "brand_name",
            "Polyglot",
            LocaleItemState::Protected {
                hash: 0,
                span: sample_span(4),
            },
        ));
        summary.total_messages = summary.items.len();
        summary.total_protected = 1;

        let protected_rows = build_summary_rows(&summary, "en", SummaryFilter::Protected, None, "");
        let protected_indices: Vec<usize> = protected_rows
            .rows
            .iter()
            .filter_map(|r| match r {
                SummaryRow::MessageItem { item_ix, .. } => Some(*item_ix),
                _ => None,
            })
            .collect();
        assert_eq!(protected_indices, vec![3]);

        let untranslated_rows =
            build_summary_rows(&summary, "en", SummaryFilter::Untranslated, None, "");
        let untranslated_indices: Vec<usize> = untranslated_rows
            .rows
            .iter()
            .filter_map(|r| match r {
                SummaryRow::MessageItem { item_ix, .. } => Some(*item_ix),
                _ => None,
            })
            .collect();
        assert_eq!(untranslated_indices, vec![1]);

        let issues_rows = build_summary_rows(&summary, "en", SummaryFilter::Issues, None, "");
        let issue_indices: Vec<usize> = issues_rows
            .rows
            .iter()
            .filter_map(|r| match r {
                SummaryRow::MessageItem { item_ix, .. } => Some(*item_ix),
                _ => None,
            })
            .collect();
        assert!(!issue_indices.contains(&3));
    }
}
