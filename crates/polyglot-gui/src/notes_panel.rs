//! Right-hand Notes sidebar for browsing, filtering and jumping to all locale notes
//! (both 1:1 `.mf2`/`.ftl` message notes and per-line plain-text document notes).

use crate::config_editor::LocaleOption;
use crate::i18n::{keys, t, tf};
use crate::{PanelTitleBar, text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list,
    px,
};
use polyglot_lib::{LocaleNoteRecord, NoteTargetKind, format_history_timestamp};
use std::path::PathBuf;

/// Vertical overdraw (in pixels) pre-rendered above and below the visible viewport.
const LIST_OVERDRAW_PX: f32 = 300.0;

const ALL_LOCALES_SENTINEL: &str = "";

#[derive(Clone)]
enum NotesLocaleOption {
    All,
    Locale(LocaleOption),
}

impl SelectItem for NotesLocaleOption {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        match self {
            Self::All => SharedString::from(t(keys::HISTORY_LOCALE_ALL)),
            Self::Locale(opt) => opt.title(),
        }
    }

    fn value(&self) -> &Self::Value {
        static ALL_VAL: SharedString = SharedString::new_static(ALL_LOCALES_SENTINEL);
        match self {
            Self::All => &ALL_VAL,
            Self::Locale(opt) => opt.value(),
        }
    }

    fn render(&self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        match self {
            Self::All => div()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(t(keys::HISTORY_LOCALE_ALL))
                .into_any_element(),
            Self::Locale(opt) => opt.render(window, cx).into_any_element(),
        }
    }

    fn matches(&self, query: &str) -> bool {
        match self {
            Self::All => t(keys::HISTORY_LOCALE_ALL)
                .to_lowercase()
                .contains(&query.to_lowercase()),
            Self::Locale(opt) => opt.matches(query),
        }
    }
}

/// Active project or workspace context displayed by [`NotesPanelView`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NotesScope {
    /// No open project or workspace.
    #[default]
    None,
    /// Notes for a single open project.
    Project {
        /// Canonical project root directory.
        project_root: PathBuf,
        /// Human-readable project name.
        project_name: String,
        /// Currently selected locale filter (`None` = all languages).
        locale: Option<String>,
        /// All configured locales in the project for quick switching.
        available_locales: Vec<String>,
    },
    /// Aggregated notes across all member projects in an open workspace.
    Workspace {
        /// Canonical workspace root directory.
        workspace_root: PathBuf,
        /// Human-readable workspace name.
        workspace_name: String,
        /// Currently selected locale filter (`None` = all languages).
        locale: Option<String>,
        /// Deduplicated union of configured locales across workspace members.
        available_locales: Vec<String>,
    },
}

/// Category filter tab selection for the Notes panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum NotesFilter {
    /// Show both message notes and document notes.
    #[default]
    All,
    /// Show only 1:1 `.mf2`/`.ftl` message notes.
    Messages,
    /// Show only per-line plain-text document notes.
    Documents,
}

impl NotesFilter {
    /// Converts this filter to the SQLite [`NoteTargetKind`] filter (`None` for `All`).
    pub fn to_target_kind(self) -> Option<NoteTargetKind> {
        match self {
            Self::All => None,
            Self::Messages => Some(NoteTargetKind::Message),
            Self::Documents => Some(NoteTargetKind::Document),
        }
    }
}

/// Locale note tagged with its owning project for both single-project and workspace views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedNoteItem {
    /// Canonical root directory of the owning project.
    pub project_root: PathBuf,
    /// Human-readable name of the owning project.
    pub project_name: String,
    /// Underlying locale note record.
    pub note: LocaleNoteRecord,
}

/// Events emitted by [`NotesPanelView`] to its host [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotesPanelEvent {
    /// User clicked the panel close button.
    Close,
    /// User changed the locale filter (`None` = all languages).
    SelectLocale(Option<String>),
    /// User switched the target kind filter (`All`, `Messages`, `Documents`).
    SetFilter(NotesFilter),
    /// User edited the search input query.
    SetSearchQuery(String),
    /// User clicked a note row to jump to its message definition or document line.
    JumpToNote {
        /// Canonical root directory of the owning project.
        project_root: PathBuf,
        /// Note record to navigate to.
        note: LocaleNoteRecord,
    },
    /// User chose "Open in Message Editor" from a message note's context menu.
    OpenInMessageEditor {
        /// Canonical root directory of the owning project.
        project_root: PathBuf,
        /// Locale tag of the message note.
        locale: String,
        /// Message key.
        entry_key: String,
    },
    /// User chose "Delete note" from a note's context menu.
    DeleteNote {
        /// Canonical root directory of the owning project.
        project_root: PathBuf,
        /// Note record to delete.
        note: LocaleNoteRecord,
    },
}

/// Right-hand Notes browser sidebar view.
pub struct NotesPanelView {
    scope: NotesScope,
    filter: NotesFilter,
    items: Vec<ScopedNoteItem>,
    total_unfiltered_count: usize,
    is_loading: bool,
    search_query: String,
    pending_sync_search_input: bool,
    search_input: Entity<InputState>,
    locale_select: Entity<SelectState<SearchableVec<NotesLocaleOption>>>,
    synced_locale_select: Option<(Option<String>, Vec<String>)>,
    list_state: ListState,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NotesPanelEvent> for NotesPanelView {}

impl NotesPanelView {
    /// Creates a new empty [`NotesPanelView`].
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(keys::NOTES_SEARCH_PLACEHOLDER)));
        let locale_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Vec::<NotesLocaleOption>::new()),
                None,
                window,
                cx,
            )
            .searchable(true)
        });
        let search_sub = cx.subscribe(&search_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let next = input.read(cx).value().to_string();
                if this.search_query != next {
                    this.search_query = next.clone();
                    cx.emit(NotesPanelEvent::SetSearchQuery(next));
                    cx.notify();
                }
            }
        });
        let locale_sub = cx.subscribe(
            &locale_select,
            |this, _sel, event: &SelectEvent<SearchableVec<NotesLocaleOption>>, cx| {
                let SelectEvent::Confirm(value) = event;
                let next_locale = value
                    .as_ref()
                    .map(|v| v.to_string())
                    .filter(|s| !s.is_empty());
                let current = this.selected_locale().map(str::to_string);
                if current != next_locale {
                    cx.emit(NotesPanelEvent::SelectLocale(next_locale));
                }
            },
        );
        let list_state = ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX));
        Self {
            scope: NotesScope::None,
            filter: NotesFilter::All,
            items: Vec::new(),
            total_unfiltered_count: 0,
            is_loading: false,
            search_query: String::new(),
            pending_sync_search_input: false,
            search_input,
            locale_select,
            synced_locale_select: None,
            list_state,
            _subscriptions: vec![search_sub, locale_sub],
        }
    }

    /// Returns the currently displayed [`NotesScope`].
    pub fn scope(&self) -> &NotesScope {
        &self.scope
    }

    /// Returns the active [`NotesFilter`].
    pub fn filter(&self) -> NotesFilter {
        self.filter
    }

    /// Returns the active locale filter (`None` = all languages).
    pub fn selected_locale(&self) -> Option<&str> {
        match &self.scope {
            NotesScope::Project { locale, .. } | NotesScope::Workspace { locale, .. } => {
                locale.as_deref()
            }
            NotesScope::None => None,
        }
    }

    /// Returns the current search query text.
    pub fn search_query(&self) -> &str {
        &self.search_query
    }

    /// Returns the currently rendered note items.
    pub fn items(&self) -> &[ScopedNoteItem] {
        &self.items
    }

    /// Returns the total unfiltered note count for the current scope.
    pub fn total_unfiltered_count(&self) -> usize {
        self.total_unfiltered_count
    }

    /// Sets the loading indicator state.
    pub fn set_loading(&mut self, loading: bool, cx: &mut Context<Self>) {
        if self.is_loading != loading {
            self.is_loading = loading;
            cx.notify();
        }
    }

    /// Clears the panel when no project or workspace is open.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.scope = NotesScope::None;
        self.items.clear();
        self.total_unfiltered_count = 0;
        self.is_loading = false;
        self.list_state.reset(0);
        cx.notify();
    }

    /// Updates the displayed scope, items and total unfiltered note count.
    pub fn set_notes(
        &mut self,
        scope: NotesScope,
        items: Vec<ScopedNoteItem>,
        total_unfiltered_count: usize,
        cx: &mut Context<Self>,
    ) {
        self.scope = scope;
        self.items = items;
        self.total_unfiltered_count = total_unfiltered_count;
        self.is_loading = false;
        self.list_state.reset(self.items.len());
        cx.notify();
    }

    /// Updates the active category filter tab silently without emitting host events.
    pub fn set_filter(&mut self, filter: NotesFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            cx.notify();
        }
    }

    /// Updates the active category filter tab and notifies the host.
    pub fn select_filter(&mut self, filter: NotesFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            cx.emit(NotesPanelEvent::SetFilter(filter));
            cx.notify();
        }
    }

    /// Sets the search query programmatically and schedules input sync on next render.
    pub fn set_search_query(&mut self, query: String, cx: &mut Context<Self>) {
        if self.search_query != query {
            self.search_query = query.clone();
            self.pending_sync_search_input = true;
            cx.emit(NotesPanelEvent::SetSearchQuery(query));
            cx.notify();
        }
    }

    /// Resets the filter and search query without emitting host events (e.g. when switching tabs).
    pub fn reset_filters_silent(&mut self, cx: &mut Context<Self>) {
        self.filter = NotesFilter::All;
        if !self.search_query.is_empty() {
            self.search_query.clear();
            self.pending_sync_search_input = true;
        }
        cx.notify();
    }

    fn sync_locale_select_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desired = match &self.scope {
            NotesScope::Project {
                locale,
                available_locales,
                ..
            }
            | NotesScope::Workspace {
                locale,
                available_locales,
                ..
            } => Some((locale.clone(), available_locales.clone())),
            NotesScope::None => None,
        };
        if self.synced_locale_select == desired {
            return;
        }
        self.synced_locale_select = desired.clone();
        match desired {
            Some((locale, available_locales)) => {
                let mut options: Vec<NotesLocaleOption> =
                    Vec::with_capacity(available_locales.len() + 1);
                options.push(NotesLocaleOption::All);
                options.extend(
                    available_locales
                        .iter()
                        .map(|tag| NotesLocaleOption::Locale(LocaleOption::from_tag(tag))),
                );
                let selected = match locale {
                    Some(loc) => SharedString::from(loc),
                    None => SharedString::new_static(ALL_LOCALES_SENTINEL),
                };
                self.locale_select.update(cx, |sel, cx| {
                    sel.set_items(SearchableVec::new(options), window, cx);
                    sel.set_selected_value(&selected, window, cx);
                });
            }
            None => {
                self.locale_select.update(cx, |sel, cx| {
                    sel.set_items(SearchableVec::new(Vec::new()), window, cx);
                    sel.set_selected_index(None, window, cx);
                });
            }
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let subtitle: SharedString = match &self.scope {
            NotesScope::None => SharedString::default(),
            NotesScope::Project { project_name, .. } => project_name.clone().into(),
            NotesScope::Workspace { workspace_name, .. } => workspace_name.clone().into(),
        };
        let count_label = (!matches!(self.scope, NotesScope::None) && !self.items.is_empty())
            .then(|| self.items.len().to_string());

        let close_btn = with_tooltip(
            "notes-close-tip",
            t(keys::TOOLTIP_NOTES_CLOSE),
            Button::new("notes-close-btn")
                .accessibility_id("notes.close-btn")
                .accessibility_label(t(keys::TOOLTIP_NOTES_CLOSE))
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .on_click(cx.listener(|_this, _ev, _window, cx| {
                    cx.emit(NotesPanelEvent::Close);
                })),
        );

        PanelTitleBar::new("notes-title-bar")
            .test_support()
            .right_gap(px(4.0))
            .left(
                Icon::new(IconName::MessageSquareText)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground),
            )
            .left(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::NOTES_PANEL_TITLE)),
            )
            .left_when(!subtitle.is_empty(), || {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(subtitle)
                    .into_any_element()
            })
            .right_when(self.is_loading, || {
                Spinner::new()
                    .xsmall()
                    .color(cx.theme().primary)
                    .into_any_element()
            })
            .right_when(count_label.is_some(), || {
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().secondary)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(count_label.unwrap_or_default())
                    .into_any_element()
            })
            .right(close_btn)
            .build(cx)
    }

    fn render_locale_select(&self) -> Option<AnyElement> {
        let available_locales = match &self.scope {
            NotesScope::Project {
                available_locales, ..
            }
            | NotesScope::Workspace {
                available_locales, ..
            } => available_locales,
            NotesScope::None => return None,
        };
        if available_locales.len() <= 1 {
            return None;
        }
        Some(
            div()
                .id("notes-locale-select")
                .test_support()
                .accessibility_id("notes.locale-select")
                .w(px(122.))
                .flex_shrink_0()
                .child(with_tooltip(
                    "notes-locale-select-tip",
                    t(keys::TOOLTIP_NOTES_LOCALE_SELECT),
                    Select::new(&self.locale_select)
                        .accessibility_label(t(keys::TOOLTIP_NOTES_LOCALE_SELECT))
                        .appearance(false)
                        .xsmall()
                        .search_placeholder(t(keys::CONFIG_EDITOR_FIELD_SOURCE_LOCALE_SEARCH))
                        .menu_width(px(236.))
                        .menu_max_h(px(260.))
                        .w_full(),
                ))
                .into_any_element(),
        )
    }

    fn render_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_filter_ix = match self.filter {
            NotesFilter::All => 0,
            NotesFilter::Messages => 1,
            NotesFilter::Documents => 2,
        };
        let has_query = !self.search_query.is_empty();
        let locale_select = self.render_locale_select();

        v_flex()
            .w_full()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .pt_1p5()
                    .pb_1()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.search_input)
                                .accessibility_id("notes.search-input")
                                .xsmall()
                                .w_full()
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .xsmall()
                                        .text_color(cx.theme().muted_foreground),
                                )
                                .when(has_query, |inp| {
                                    inp.suffix(with_tooltip(
                                        "notes-search-clear-tip",
                                        t(keys::TOOLTIP_NOTES_SEARCH_CLEAR),
                                        Button::new("notes-search-clear-btn")
                                            .accessibility_id("notes.search-clear")
                                            .accessibility_label(t(
                                                keys::TOOLTIP_NOTES_SEARCH_CLEAR,
                                            ))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::X)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.set_search_query(String::new(), cx);
                                                this.search_input.update(cx, |state, cx| {
                                                    state.focus(window, cx);
                                                });
                                            })),
                                    ))
                                }),
                        ),
                    )
                    .when_some(locale_select, |row, sel| row.child(sel)),
            )
            .child(
                div()
                    .id("notes-filter-tabs-wrap")
                    .test_support()
                    .w_full()
                    .px_2()
                    .child(
                        TabBar::new("notes-filter-tabs")
                            .underline()
                            .xsmall()
                            .selected_index(selected_filter_ix)
                            .on_click(cx.listener(|this, ix: &usize, _window, cx| {
                                let filter = match *ix {
                                    1 => NotesFilter::Messages,
                                    2 => NotesFilter::Documents,
                                    _ => NotesFilter::All,
                                };
                                this.select_filter(filter, cx);
                            }))
                            .child(
                                Tab::new()
                                    .accessibility_id("notes.filter.all")
                                    .aria_label(t(keys::NOTES_FILTER_ALL))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_NOTES_FILTER_ALL)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .label(t(keys::NOTES_FILTER_ALL)),
                            )
                            .child(
                                Tab::new()
                                    .accessibility_id("notes.filter.messages")
                                    .aria_label(t(keys::NOTES_FILTER_MESSAGES))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_NOTES_FILTER_MESSAGES)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .label(t(keys::NOTES_FILTER_MESSAGES)),
                            )
                            .child(
                                Tab::new()
                                    .accessibility_id("notes.filter.documents")
                                    .aria_label(t(keys::NOTES_FILTER_DOCUMENTS))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_NOTES_FILTER_DOCUMENTS)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .label(t(keys::NOTES_FILTER_DOCUMENTS)),
                            ),
                    ),
            )
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.items.get(ix) else {
            return div().into_any_element();
        };
        let is_workspace = matches!(self.scope, NotesScope::Workspace { .. });
        let is_message = item.note.target_kind == NoteTargetKind::Message;
        let icon = if is_message {
            IconName::MessageSquareText
        } else {
            IconName::FileText
        };
        let target_label = match item.note.target_kind {
            NoteTargetKind::Message => item.note.target_key.clone(),
            NoteTargetKind::Document => {
                let line = item.note.line_number.unwrap_or(0) + 1;
                format!("{}:{line}", item.note.target_key)
            }
        };
        let preview = format_note_preview(&item.note.body);
        let timestamp = format_history_timestamp(item.note.updated_at);
        let author = item.note.author_label.trim();
        let meta_line = if author.is_empty() {
            timestamp
        } else {
            format!("{author} · {timestamp}")
        };
        let row_aria = tf(
            keys::NOTES_ROW_ARIA_LABEL,
            &[
                ("target", target_label.as_str().into()),
                ("locale", item.note.locale.as_str().into()),
            ],
        );

        let project_root = item.project_root.clone();
        let note = item.note.clone();
        let view_entity = cx.entity().clone();
        let project_root_ctx = project_root.clone();
        let note_ctx = note.clone();

        v_flex()
            .id(("notes-row", ix))
            .test_support()
            .accessibility_id(format!("notes.item.{ix}"))
            .aria_label(row_aria)
            .w_full()
            .gap_1()
            .px_2p5()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().list_hover))
            .on_click(cx.listener(move |_this, _ev, _window, cx| {
                cx.emit(NotesPanelEvent::JumpToNote {
                    project_root: project_root.clone(),
                    note: note.clone(),
                });
            }))
            .context_menu(move |menu, _window, _cx| {
                build_note_context_menu(
                    menu,
                    view_entity.clone(),
                    project_root_ctx.clone(),
                    note_ctx.clone(),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        Icon::new(icon)
                            .xsmall()
                            .flex_shrink_0()
                            .text_color(cx.theme().info),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(target_label),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1()
                            .py_0p5()
                            .rounded_sm()
                            .bg(cx.theme().secondary)
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(item.note.locale.clone()),
                    )
                    .when(is_workspace, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(90.))
                                .px_1()
                                .py_0p5()
                                .rounded_sm()
                                .bg(cx.theme().muted)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(item.project_name.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(preview),
            )
            .child(
                div()
                    .w_full()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(meta_line),
            )
            .into_any_element()
    }
}

fn build_note_context_menu(
    menu: PopupMenu,
    view_entity: Entity<NotesPanelView>,
    project_root: PathBuf,
    note: LocaleNoteRecord,
) -> PopupMenu {
    let jump_label = if note.target_kind == NoteTargetKind::Message {
        t(keys::NOTES_CTX_JUMP_TO_DEFINITION)
    } else {
        t(keys::NOTES_CTX_JUMP_TO_LINE)
    };
    let view_jump = view_entity.clone();
    let root_jump = project_root.clone();
    let note_jump = note.clone();
    let mut menu = menu.item(
        PopupMenuItem::new(jump_label)
            .icon(IconName::FileText)
            .on_click(move |_, _window, cx| {
                view_jump.update(cx, |_this, cx| {
                    cx.emit(NotesPanelEvent::JumpToNote {
                        project_root: root_jump.clone(),
                        note: note_jump.clone(),
                    });
                });
            }),
    );

    if note.target_kind == NoteTargetKind::Message {
        let view_msg = view_entity.clone();
        let root_msg = project_root.clone();
        let locale = note.locale.clone();
        let key = note.target_key.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::NOTES_CTX_OPEN_MESSAGE_EDITOR))
                .icon(IconName::SquarePen)
                .on_click(move |_, _window, cx| {
                    view_msg.update(cx, |_this, cx| {
                        cx.emit(NotesPanelEvent::OpenInMessageEditor {
                            project_root: root_msg.clone(),
                            locale: locale.clone(),
                            entry_key: key.clone(),
                        });
                    });
                }),
        );
    }

    let copy_body = note.body.clone();
    menu = menu.item(
        PopupMenuItem::new(t(keys::NOTES_CTX_COPY))
            .icon(IconName::Copy)
            .on_click(move |_, _window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_body.clone()));
            }),
    );

    menu.separator().item(
        PopupMenuItem::new(t(keys::NOTES_CTX_DELETE))
            .icon(IconName::Trash)
            .on_click(move |_, _window, cx| {
                view_entity.update(cx, |_this, cx| {
                    cx.emit(NotesPanelEvent::DeleteNote {
                        project_root: project_root.clone(),
                        note: note.clone(),
                    });
                });
            }),
    )
}

impl Render for NotesPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_locale_select_if_needed(window, cx);
        if self.pending_sync_search_input {
            self.pending_sync_search_input = false;
            let val = self.search_query.clone();
            self.search_input.update(cx, |state, cx| {
                state.set_value(val, window, cx);
            });
        }

        let empty_message = match &self.scope {
            NotesScope::None => Some(t(keys::NOTES_EMPTY_NO_CONTEXT)),
            _ if self.total_unfiltered_count == 0 && self.items.is_empty() => {
                Some(t(keys::NOTES_EMPTY_NO_NOTES))
            }
            _ if self.items.is_empty() => Some(t(keys::NOTES_EMPTY_NO_MATCHES)),
            _ => None,
        };

        let view = cx.entity().clone();
        v_flex()
            .id("notes-panel")
            .accessibility_id("notes.panel")
            .aria_label(t(keys::NOTES_PANEL_TITLE))
            .size_full()
            .bg(cx.theme().sidebar)
            .border_l_1()
            .border_color(cx.theme().border)
            .child(self.render_header(cx))
            .when(!matches!(self.scope, NotesScope::None), |el| {
                el.child(self.render_controls(cx))
            })
            .child(if self.is_loading && self.items.is_empty() {
                v_flex()
                    .id("notes-loading-preloader")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .px_4()
                    .child(Spinner::new().small().color(cx.theme().primary))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .text_center()
                            .child(t(keys::NOTES_LOADING)),
                    )
                    .into_any_element()
            } else if let Some(msg) = empty_message {
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .px_4()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .text_center()
                            .child(msg),
                    )
                    .into_any_element()
            } else {
                div()
                    .id("notes-list-container")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        list(self.list_state.clone(), move |ix, _window, cx| {
                            view.update(cx, |this, cx| this.render_row(ix, cx))
                        })
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.list_state)
                    .into_any_element()
            })
    }
}

fn format_note_preview(raw: &str) -> String {
    let trimmed = raw.trim();
    let lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let joined = lines.join(" ");
    let mut chars = joined.chars();
    let snippet: String = chars.by_ref().take(180).collect();
    let truncated = chars.next().is_some();
    if truncated && !snippet.ends_with('…') {
        format!("{snippet}…")
    } else {
        snippet
    }
}
