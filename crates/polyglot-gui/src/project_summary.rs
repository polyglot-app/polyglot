//! Project-wide translation status overview rendered when a configured project is opened
//! or when its project root is selected in the left workspace tree.

use crate::i18n::{keys, source_format_label, t, tf};
use crate::workspace_model::CompileStatus;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyView, App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use polyglot_core::{
    DuplicateKeyOccurrence, ExtraKeyEntry, LocaleItemState, LocaleStatusSummary,
    MessageStatusEntry, ProjectStatusSummary, SourceFormat, SpanInfo,
};
use std::path::{Path, PathBuf};

/// Navigation events emitted by [`ProjectSummaryView`] back to `PolyglotStudio`.
#[derive(Debug, Clone)]
pub enum ProjectSummaryEvent {
    /// Open the source/target file and jump cursor to the span's `(line, column)` if available.
    JumpToSpan { span: SpanInfo },
    /// Open `polyglot.toml` to configure locales or targets.
    OpenConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SummaryFilter {
    #[default]
    All,
    Issues,
    Missing,
    Untranslated,
    Duplicates,
    Extra,
    Translated,
}

/// Interactive project overview backed by the in-memory [`ProjectStatusSummary`] cache.
pub struct ProjectSummaryView {
    project_name: String,
    project_root: PathBuf,
    source_format: SourceFormat,
    source_locale: String,
    target_count: usize,
    compile_status: CompileStatus,
    summary: Option<ProjectStatusSummary>,
    search_input: Entity<InputState>,
    search_query: String,
    filter: SummaryFilter,
    locale_filter: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProjectSummaryEvent> for ProjectSummaryView {}

impl ProjectSummaryView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::SUMMARY_SEARCH_PLACEHOLDER))
        });
        let search_sub = cx.subscribe_in(&search_input, window, Self::on_search_event);

        Self {
            project_name: String::new(),
            project_root: PathBuf::new(),
            source_format: SourceFormat::default(),
            source_locale: String::new(),
            target_count: 0,
            compile_status: CompileStatus::NoProject,
            summary: None,
            search_input,
            search_query: String::new(),
            filter: SummaryFilter::All,
            locale_filter: None,
            _subscriptions: vec![search_sub],
        }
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
        self.summary = summary;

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

        cx.notify();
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
                cx.notify();
            }
        }
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_query.clear();
        self.search_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    fn format_span(&self, span: &SpanInfo) -> Option<String> {
        let file = span.file.as_ref()?;
        let rel = file
            .strip_prefix(&self.project_root)
            .unwrap_or(file.as_path());
        let mut out = rel.display().to_string();
        if let Some(line) = span.line {
            out.push_str(&format!(":{line}"));
        }
        Some(out)
    }

    fn item_matches_filters(&self, item: &MessageStatusEntry) -> bool {
        let query = self.search_query.trim().to_ascii_lowercase();
        if !query.is_empty()
            && !item.key.to_ascii_lowercase().contains(&query)
            && !item.source_preview.to_ascii_lowercase().contains(&query)
        {
            return false;
        }

        let locale_statuses: Vec<(&String, &polyglot_core::LocaleItemStatus)> =
            if let Some(ref loc) = self.locale_filter {
                item.locales
                    .get_key_value(loc)
                    .into_iter()
                    .collect()
            } else {
                item.locales.iter().collect()
            };

        let source_dup = self
            .locale_filter
            .as_deref()
            .is_none_or(|l| l == self.source_locale)
            && !item.source_duplicates.is_empty();

        match self.filter {
            SummaryFilter::All => true,
            SummaryFilter::Extra => false,
            SummaryFilter::Issues => {
                source_dup
                    || locale_statuses.iter().any(|(_, s)| {
                        !s.state.is_translated() || !s.duplicates.is_empty()
                    })
            }
            SummaryFilter::Missing => locale_statuses.iter().any(|(_, s)| s.state.is_missing()),
            SummaryFilter::Untranslated => locale_statuses
                .iter()
                .any(|(_, s)| s.state.is_untranslated()),
            SummaryFilter::Duplicates => {
                source_dup
                    || locale_statuses
                        .iter()
                        .any(|(_, s)| !s.duplicates.is_empty())
            }
            SummaryFilter::Translated => {
                !source_dup
                    && !locale_statuses.is_empty()
                    && locale_statuses
                        .iter()
                        .all(|(_, s)| s.state.is_translated() && s.duplicates.is_empty())
            }
        }
    }

    fn extra_matches_filters(&self, extra: &ExtraKeyEntry) -> bool {
        if !matches!(
            self.filter,
            SummaryFilter::All | SummaryFilter::Issues | SummaryFilter::Extra
        ) {
            return false;
        }
        if let Some(ref loc) = self.locale_filter
            && &extra.locale != loc
        {
            return false;
        }
        let query = self.search_query.trim().to_ascii_lowercase();
        query.is_empty()
            || extra.key.to_ascii_lowercase().contains(&query)
            || extra.preview.to_ascii_lowercase().contains(&query)
            || extra.locale.to_ascii_lowercase().contains(&query)
    }

    fn duplicate_matches_filters(&self, dup: &DuplicateKeyOccurrence) -> bool {
        if !matches!(
            self.filter,
            SummaryFilter::All | SummaryFilter::Issues | SummaryFilter::Duplicates
        ) {
            return false;
        }
        if let Some(ref loc) = self.locale_filter
            && &dup.locale != loc
        {
            return false;
        }
        let query = self.search_query.trim().to_ascii_lowercase();
        query.is_empty()
            || dup.key.to_ascii_lowercase().contains(&query)
            || dup.locale.to_ascii_lowercase().contains(&query)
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let source_span = item.source_span.clone();
        let source_loc_label = self.format_span(&item.source_span);
        let source_dup_span = item.source_duplicates.first().cloned();

        let visible_locales: Vec<(String, polyglot_core::LocaleItemStatus)> =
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

        v_flex()
            .id(("summary-item-row", ix))
            .w_full()
            .px_3()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.6))
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.28)))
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
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ProjectSummaryEvent::JumpToSpan {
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
                                .accessibility_id(format!("summary.item.{ix}.source-duplicate"))
                                .aria_label(source_dup_tip.clone())
                                .tooltip(text_tooltip(source_dup_tip))
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(ProjectSummaryEvent::JumpToSpan {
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
                col.child(
                    h_flex()
                        .flex_wrap()
                        .gap_1p5()
                        .pt_0p5()
                        .children(visible_locales.into_iter().enumerate().map(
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
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.stop_propagation();
                                                cx.emit(ProjectSummaryEvent::JumpToSpan {
                                                    span: jump_span.clone(),
                                                });
                                            }))
                                            .child(status_chip(label, color, cx)),
                                    )
                                    .when_some(dup_span, |wrap, d_span| {
                                        wrap.child(
                                            div()
                                                .id(("summary-item-loc-dup", ix * 1024 + loc_ix))
                                                .accessibility_id(format!(
                                                    "summary.item.{ix}.locale.{loc_code}.duplicate"
                                                ))
                                                .aria_label(loc_dup_tip.clone())
                                                .tooltip(text_tooltip(loc_dup_tip))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.emit(ProjectSummaryEvent::JumpToSpan {
                                                        span: d_span.clone(),
                                                    });
                                                }))
                                                .child(status_chip(
                                                    t(keys::SUMMARY_BADGE_DUPLICATE),
                                                    cx.theme().danger,
                                                    cx,
                                                )),
                                        )
                                    })
                            },
                        )),
                )
            })
    }

    fn render_extra_row(
        &self,
        ix: usize,
        extra: &ExtraKeyEntry,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let span = extra.span.clone();
        let loc_label = self.format_span(&extra.span);
        let extra_tip = tf(
            keys::TOOLTIP_SUMMARY_JUMP_EXTRA,
            &[
                ("key", extra.key.as_str().into()),
                ("locale", extra.locale.as_str().into()),
            ],
        );

        v_flex()
            .id(("summary-extra-row", ix))
            .accessibility_id(format!("summary.extra.{ix}"))
            .aria_label(extra_tip.clone())
            .tooltip(text_tooltip(extra_tip))
            .w_full()
            .px_3()
            .py_2()
            .gap_0p5()
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.6))
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().secondary.opacity(0.28)))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ProjectSummaryEvent::JumpToSpan { span: span.clone() });
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let first_span = dup.first_span.clone();
        let dup_span = dup.duplicate_span.clone();
        let first_loc_str = self
            .format_span(&dup.first_span)
            .unwrap_or_else(|| "?".to_string());
        let dup_loc_str = self
            .format_span(&dup.duplicate_span)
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

        h_flex()
            .id(("summary-dup-row", ix))
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .flex_wrap()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.6))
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
                    .cursor_pointer()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .hover(|s| s.text_color(cx.theme().primary))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectSummaryEvent::JumpToSpan {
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
                    .cursor_pointer()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .hover(|s| s.text_color(cx.theme().primary))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectSummaryEvent::JumpToSpan {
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
        Button::new(id)
            .accessibility_id(accessibility_id)
            .xsmall()
            .map(|btn| if active { btn.primary() } else { btn.outline() })
            .label(text)
            .tooltip(tooltip_text)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.filter = target;
                cx.notify();
            }))
    }
}

fn text_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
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
        let format_label = source_format_label(self.source_format);
        let source_badge = tf(
            keys::SUMMARY_SOURCE_LOCALE_BADGE,
            &[("locale", self.source_locale.as_str().into())],
        );

        let Some(summary) = self.summary.clone() else {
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
        };

        let coverage_text = summary
            .overall_completion_percent()
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "—".to_string());
        let coverage_accent = summary.overall_completion_percent().map(|p| {
            if p == 100 && summary.total_duplicate_keys == 0 && summary.total_extra_keys == 0 {
                cx.theme().success
            } else if p >= 50 {
                cx.theme().warning
            } else {
                cx.theme().danger
            }
        });

        let visible_locales_summary: Vec<&LocaleStatusSummary> = summary
            .locales
            .iter()
            .filter(|l| !l.is_source || l.duplicate_count > 0)
            .collect();

        let filtered_items: Vec<&MessageStatusEntry> = summary
            .items
            .iter()
            .filter(|item| self.item_matches_filters(item))
            .collect();

        let filtered_extras: Vec<&ExtraKeyEntry> = summary
            .extra_items
            .iter()
            .filter(|e| self.extra_matches_filters(e))
            .collect();

        let filtered_duplicates: Vec<&DuplicateKeyOccurrence> = summary
            .duplicates
            .iter()
            .filter(|d| self.duplicate_matches_filters(d))
            .collect();

        let issues_count = summary
            .items
            .iter()
            .filter(|i| i.has_issues())
            .count()
            + summary.total_extra_keys;
        let has_search = !self.search_query.is_empty();
        let active_locale_filter = self.locale_filter.clone();
        let is_compiling = self.compile_status == CompileStatus::Compiling;

        div()
            .id("project-summary-scroll")
            .size_full()
            .overflow_y_scrollbar()
            .bg(cx.theme().background)
            .child(
                v_flex()
                    .w_full()
                    .p_5()
                    .gap_5()
                    // 1. Header
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .flex_wrap()
                            .child(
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
                                    .child(Tag::secondary().small().outline().child(source_badge)),
                            )
                            .when(is_compiling, |hdr| {
                                hdr.child(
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
                            }),
                    )
                    // 2. Top Statistics Strip
                    .child(
                        h_flex()
                            .w_full()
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
                            )),
                    )
                    // 3. Per-Locale Breakdown
                    .child(
                        v_flex()
                            .w_full()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::SUMMARY_LOCALES_HEADING)),
                            )
                            .child(if visible_locales_summary.is_empty() {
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
                                    .child(
                                        Button::new("summary-configure-locales-btn")
                                            .accessibility_id("summary.configure-locales")
                                            .xsmall()
                                            .outline()
                                            .icon(IconName::Settings2)
                                            .label(t(keys::SUMMARY_ADD_LOCALES_BTN))
                                            .tooltip(t(keys::TOOLTIP_SUMMARY_CONFIGURE_LOCALES))
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(ProjectSummaryEvent::OpenConfig);
                                            })),
                                    )
                                    .into_any_element()
                            } else {
                                v_flex()
                                    .w_full()
                                    .gap_1p5()
                                    .children(
                                        visible_locales_summary
                                            .iter()
                                            .enumerate()
                                            .map(|(ix, loc)| self.render_locale_row(ix, loc, cx)),
                                    )
                                    .into_any_element()
                            }),
                    )
                    // 4. Filter & Search Toolbar
                    .child(
                        v_flex()
                            .w_full()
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
                                            .child(
                                                Input::new(&self.search_input)
                                                    .accessibility_id("summary.search")
                                                    .aria_label(t(keys::TOOLTIP_SUMMARY_SEARCH))
                                                    .small()
                                                    .suffix(if has_search {
                                                        Button::new("summary-search-clear-btn")
                                                            .accessibility_id(
                                                                "summary.search.clear",
                                                            )
                                                            .accessibility_label(t(
                                                                keys::TOOLTIP_SUMMARY_SEARCH_CLEAR,
                                                            ))
                                                            .tooltip(t(
                                                                keys::TOOLTIP_SUMMARY_SEARCH_CLEAR,
                                                            ))
                                                            .xsmall()
                                                            .ghost()
                                                            .icon(IconName::X)
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.clear_search(window, cx);
                                                                },
                                                            ))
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
                                        bar.child(
                                            Button::new("summary-clear-locale-filter")
                                                .accessibility_id("summary.locale-filter.clear")
                                                .xsmall()
                                                .primary()
                                                .icon(IconName::X)
                                                .label(tf(
                                                    keys::SUMMARY_LOCALE_FILTER_CLEAR,
                                                    &[("locale", loc.as_str().into())],
                                                ))
                                                .tooltip(clear_tip)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.locale_filter = None;
                                                    cx.notify();
                                                })),
                                        )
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
                            ),
                    )
                    // 5. Duplicate Keys Detail Section (when duplicates exist and match filter)
                    .when(!filtered_duplicates.is_empty(), |col| {
                        col.child(
                            v_flex()
                                .w_full()
                                .gap_1p5()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(cx.theme().danger)
                                                .child(t(keys::SUMMARY_DUPLICATES_HEADING)),
                                        )
                                        .child(status_chip(
                                            filtered_duplicates.len().to_string(),
                                            cx.theme().danger,
                                            cx,
                                        )),
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(cx.theme().danger.opacity(0.4))
                                        .children(
                                            filtered_duplicates
                                                .iter()
                                                .enumerate()
                                                .map(|(ix, d)| self.render_duplicate_row(ix, d, cx)),
                                        ),
                                ),
                        )
                    })
                    // 6. Extraneous (Target-Only) Keys Section
                    .when(!filtered_extras.is_empty(), |col| {
                        col.child(
                            v_flex()
                                .w_full()
                                .gap_1p5()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(cx.theme().warning)
                                                .child(t(keys::SUMMARY_EXTRA_HEADING)),
                                        )
                                        .child(status_chip(
                                            filtered_extras.len().to_string(),
                                            cx.theme().warning,
                                            cx,
                                        )),
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(cx.theme().warning.opacity(0.4))
                                        .children(
                                            filtered_extras
                                                .iter()
                                                .enumerate()
                                                .map(|(ix, e)| self.render_extra_row(ix, e, cx)),
                                        ),
                                ),
                        )
                    })
                    // 7. Source Messages List
                    .when(self.filter != SummaryFilter::Extra, |col| {
                        col.child(
                            v_flex()
                                .w_full()
                                .gap_1p5()
                                .child(
                                    h_flex()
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
                                                    &[
                                                        ("shown", filtered_items.len().into()),
                                                        ("total", summary.total_messages.into()),
                                                    ],
                                                )),
                                        ),
                                )
                                .child(if summary.items.is_empty() {
                                    div()
                                        .w_full()
                                        .px_3()
                                        .py_4()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(tf(
                                            keys::SUMMARY_ITEMS_EMPTY,
                                            &[("locale", summary.source_locale.as_str().into())],
                                        ))
                                        .into_any_element()
                                } else if filtered_items.is_empty() {
                                    div()
                                        .w_full()
                                        .px_3()
                                        .py_4()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(t(keys::SUMMARY_ITEMS_NO_MATCH))
                                        .into_any_element()
                                } else {
                                    v_flex()
                                        .w_full()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .children(
                                            filtered_items
                                                .iter()
                                                .enumerate()
                                                .map(|(ix, item)| self.render_item_row(ix, item, cx)),
                                        )
                                        .into_any_element()
                                }),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// Ensures `path` is normalized relative to `project_root` if needed.
#[allow(dead_code)]
pub fn resolve_span_path(project_root: &Path, span: &SpanInfo) -> Option<PathBuf> {
    span.file.as_ref().map(|p| {
        if p.is_absolute() {
            p.clone()
        } else {
            project_root.join(p)
        }
    })
}
