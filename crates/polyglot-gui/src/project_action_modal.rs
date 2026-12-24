use crate::command_palette::step_selection;
use crate::i18n::{keys, source_format_label, t, target_format_label, tf};
use crate::{text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IndexPath, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, list, px,
};
use polyglot_lib::{
    EnforceableProtectedStats, PlainTextFormat, SUPPORTED_LOCALES, SourceFormat, StaleKeysStats,
    SupportedLocale, SyncKeysStats, TargetFormat,
};
use std::collections::HashSet;

const MODAL_WIDTH_PX: f32 = 520.0;
const LIST_MAX_HEIGHT_PX: f32 = 340.0;
const LIST_OVERDRAW_PX: f32 = 300.0;

/// Formats a [`SupportedLocale`] for display in the Add Language list.
pub fn format_locale_menu_label(loc: &SupportedLocale) -> String {
    if loc.native_name.eq_ignore_ascii_case(loc.english_name) {
        format!("{} — {}", loc.tag, loc.english_name)
    } else {
        format!("{} — {} ({})", loc.tag, loc.english_name, loc.native_name)
    }
}

/// Returns all [`SupportedLocale`] entries matching `query` by tag, English name, or native name.
pub fn filtered_locales(query: &str) -> Vec<&'static SupportedLocale> {
    let query_lower = query.trim().to_ascii_lowercase();
    SUPPORTED_LOCALES
        .iter()
        .filter(|loc| {
            query_lower.is_empty()
                || loc.tag.to_ascii_lowercase().contains(&query_lower)
                || loc.english_name.to_ascii_lowercase().contains(&query_lower)
                || loc.native_name.to_ascii_lowercase().contains(&query_lower)
        })
        .collect()
}

/// Returns all [`TargetFormat`] variants matching `query`, sorted alphabetically by localized label.
///
/// Reused by both the tree view context menu and the floating Add Target modal.
pub fn sorted_filtered_target_formats(query: &str) -> Vec<(TargetFormat, String)> {
    let query_lower = query.trim().to_ascii_lowercase();
    let mut sorted_formats: Vec<(TargetFormat, String)> = TargetFormat::ALL
        .iter()
        .copied()
        .map(|fmt| (fmt, target_format_label(fmt)))
        .filter(|(fmt, label)| {
            query_lower.is_empty()
                || label.to_ascii_lowercase().contains(&query_lower)
                || fmt.default_id().to_ascii_lowercase().contains(&query_lower)
        })
        .collect();
    sorted_formats.sort_by(|(_, a), (_, b)| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    sorted_formats
}

/// Renders the shared form body for creating a new source file.
///
/// Reused by both the tree view New File dialog and the floating New Source File modal.
pub fn render_new_file_form_body(
    name_input: &Entity<InputState>,
    hint: String,
    err_msg: Option<String>,
    cx: &App,
) -> AnyElement {
    v_flex()
        .gap_2()
        .py_1()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(t(keys::DIALOG_NEW_FILE_LABEL)),
        )
        .child(
            div()
                .id("dialog-new-file-input-wrap")
                .tooltip(text_tooltip(t(keys::TOOLTIP_DIALOG_NEW_FILE_INPUT)))
                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                .child(
                    Input::new(name_input)
                        .accessibility_id("dialog.new-file.name")
                        .aria_label(t(keys::DIALOG_NEW_FILE_LABEL))
                        .small(),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(hint),
        )
        .when_some(err_msg, |col, err| {
            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
        })
        .into_any_element()
}

/// Selectable file-type option for the New Source File dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFileTypeOption {
    /// File extension without leading dot (e.g. `"mf2"`, `"ftl"`, `"md"`).
    pub ext: &'static str,
    /// Full display label including extension in parentheses (e.g. `"Markdown (.md)"`).
    pub label: SharedString,
    /// Value string matching `ext`.
    value: SharedString,
}

impl SelectItem for SourceFileTypeOption {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

/// Builds the ordered file-type dropdown options for creating a new source file
/// (project structured format first, followed by plain-text document formats).
pub fn new_source_file_type_options(_default_ext: &str) -> Vec<SourceFileTypeOption> {
    let (primary_ext, primary_label) = ("mf2", source_format_label(SourceFormat::IcuV2));
    let mut opts = Vec::with_capacity(1 + PlainTextFormat::ALL.len());
    opts.push(SourceFileTypeOption {
        ext: primary_ext,
        label: SharedString::from(primary_label),
        value: SharedString::new_static(primary_ext),
    });
    for &fmt in PlainTextFormat::ALL {
        let ext = fmt.extension();
        opts.push(SourceFileTypeOption {
            ext,
            label: SharedString::new_static(fmt.display_name()),
            value: SharedString::new_static(ext),
        });
    }
    opts
}

/// Supported file extension choices for creating a new source file (project structured format
/// plus plain-text document formats).
pub fn new_source_file_extensions(default_ext: &str) -> Vec<&'static str> {
    new_source_file_type_options(default_ext)
        .into_iter()
        .map(|o| o.ext)
        .collect()
}

/// Renders the file-type dropdown menu (full format name with extension in parentheses).
pub fn render_file_type_dropdown(
    select_state: &Entity<SelectState<SearchableVec<SourceFileTypeOption>>>,
    cx: &App,
) -> AnyElement {
    let label = t(keys::DIALOG_NEW_FILE_TYPE_LABEL);
    v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(label.clone()),
        )
        .child(
            div()
                .id("dialog-new-file-type-wrap")
                .accessibility_id("dialog.new-file.type")
                .w_full()
                .child(
                    Select::new(select_state)
                        .accessibility_label(label)
                        .small()
                        .w_full(),
                ),
        )
        .into_any_element()
}

/// Renders the shared Cancel / Create footer for the new source file view.
///
/// Reused by both the tree view New File dialog and the floating New Source File modal.
pub fn render_new_file_form_footer(
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    on_create: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .w_full()
        .justify_end()
        .gap_2()
        .child(with_tooltip(
            "new-file-cancel-tip",
            t(keys::TOOLTIP_DIALOG_CANCEL),
            Button::new("new-file-cancel-btn")
                .accessibility_id("dialog.new-file.cancel")
                .small()
                .outline()
                .label(t(keys::DIALOG_CANCEL_BTN))
                .on_click(move |_, window, cx| on_cancel(window, cx)),
        ))
        .child(with_tooltip(
            "new-file-create-tip",
            t(keys::TOOLTIP_DIALOG_NEW_FILE_CREATE),
            Button::new("new-file-create-btn")
                .accessibility_id("dialog.new-file.create")
                .small()
                .primary()
                .icon(IconName::FilePlus)
                .label(t(keys::DIALOG_NEW_FILE_BTN))
                .on_click(move |_, window, cx| on_create(window, cx)),
        ))
        .into_any_element()
}

/// Which project action flow the floating modal is hosting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectActionKind {
    /// Create a new localization source file in the source locale.
    NewSourceFile,
    /// Create a new nested folder inside the source locale.
    NewFolder,
    /// Add a new target locale to a project or workspace.
    AddLanguage,
    /// Synchronize keys deterministically and update translations with the AI assistant.
    UpdateTranslations,
    /// Add a new output target format to a project.
    AddTarget,
    /// Revert altered protected glossary terms back to their canonical form.
    EnforceProtectedTerms,
    /// Copy missing source keys into target locales.
    SyncMissingKeys,
    /// Delete target-only keys that no longer exist in the source locale.
    RemoveStaleKeys,
    /// Purge stored SQLite database records and FTS5 indexes for a project or workspace.
    ManageDatabase,
}

/// Snapshot of an open project (or workspace scope) presented in [`ProjectActionModal`].
#[derive(Clone, Debug)]
pub struct ProjectOption {
    /// Index of the project in the studio's open project list.
    pub project_ix: usize,
    /// Index of the enclosing workspace when this option represents a workspace scope.
    pub workspace_ix: Option<usize>,
    /// Visual tree nesting level (`0` for workspaces and standalone projects, `1` for workspace members).
    pub indent_level: u8,
    /// Human-readable project or workspace name shown in the picker.
    pub display_name: String,
    /// BCP 47 tag of the project's source locale.
    pub source_locale: String,
    /// Whether the project has a valid configuration.
    pub is_configured: bool,
    /// Whether the project is currently locked against modifications.
    pub is_locked: bool,
    /// File extension used for new source files in this project.
    pub source_ext: String,
    /// Output target formats already configured for this project.
    pub used_targets: HashSet<TargetFormat>,
    /// Lowercased BCP 47 locale tags already present in this project or workspace.
    pub used_locales: HashSet<String>,
    /// Summary of protected glossary term violations that can be reverted.
    pub enforceable_protected: EnforceableProtectedStats,
    /// Summary of missing keys that can be synced from the source locale.
    pub sync_keys: SyncKeysStats,
    /// Summary of stale target-only keys that can be removed.
    pub stale_keys: StaleKeysStats,
    /// Up to a few sample stale target-only key names that would be deleted.
    pub extra_key_samples: Vec<String>,
}

impl ProjectOption {
    /// Returns `true` if the project is configured and not locked.
    pub fn is_selectable(&self) -> bool {
        self.is_configured && !self.is_locked
    }

    /// Returns `true` if this option can be selected for the given `kind`.
    pub fn is_selectable_for(&self, kind: ProjectActionKind) -> bool {
        if kind == ProjectActionKind::ManageDatabase {
            return true;
        }
        self.is_selectable()
            && match kind {
                ProjectActionKind::EnforceProtectedTerms => !self.enforceable_protected.is_empty(),
                ProjectActionKind::SyncMissingKeys => !self.sync_keys.is_empty(),
                ProjectActionKind::RemoveStaleKeys => !self.stale_keys.is_empty(),
                ProjectActionKind::NewSourceFile
                | ProjectActionKind::NewFolder
                | ProjectActionKind::AddLanguage
                | ProjectActionKind::UpdateTranslations
                | ProjectActionKind::AddTarget
                | ProjectActionKind::ManageDatabase => true,
            }
    }
}

/// Events emitted by [`ProjectActionModal`] to [`crate::PolyglotStudio`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectActionModalEvent {
    /// Emitted when the modal is dismissed without completing an action.
    Closed,
    /// Emitted when the user chooses to open an existing project from the empty state.
    OpenProject,
    /// Emitted when the user chooses to create a new project from the empty state.
    NewProject,
    /// Emitted when the user submits a new source file name.
    SubmitNewSourceFile {
        /// Index of the target project.
        project_ix: usize,
        /// Source locale tag where the file will be created.
        locale: String,
        /// Unnormalized file name entered by the user.
        raw_name: String,
        /// Selected file extension (e.g. `"mf2"`, `"ftl"`, `"md"`, `"txt"`).
        ext: String,
    },
    /// Emitted when the user submits a new nested folder name.
    SubmitNewFolder {
        /// Index of the target project.
        project_ix: usize,
        /// Source locale tag where the folder will be created.
        locale: String,
        /// Unnormalized folder name entered by the user.
        raw_name: String,
    },
    /// Emitted when the user selects a locale to add.
    SelectLanguage {
        /// Index of the target project.
        project_ix: usize,
        /// Optional workspace index when adding a language across a workspace.
        workspace_ix: Option<usize>,
        /// Selected BCP 47 locale tag.
        tag: String,
    },
    /// Emitted when the user selects an output target format to add.
    SelectOutputTarget {
        /// Index of the target project.
        project_ix: usize,
        /// Selected output target format.
        format: TargetFormat,
    },
    /// Emitted when the user confirms enforcing protected glossary terms.
    ConfirmEnforceProtectedTerms {
        /// Index of the target project.
        project_ix: usize,
        /// Optional workspace index when acting on a workspace.
        workspace_ix: Option<usize>,
    },
    /// Emitted when the user confirms syncing missing keys.
    ConfirmSyncMissingKeys {
        /// Index of the target project.
        project_ix: usize,
        /// Optional workspace index when acting on a workspace.
        workspace_ix: Option<usize>,
    },
    /// Emitted when the user confirms syncing keys and updating translations with the AI assistant.
    ConfirmUpdateTranslations {
        /// Index of the target project.
        project_ix: usize,
        /// Optional workspace index when acting on a workspace.
        workspace_ix: Option<usize>,
    },
    /// Emitted when the user confirms removing stale target-only keys.
    ConfirmRemoveStaleKeys {
        /// Index of the target project.
        project_ix: usize,
        /// Optional workspace index when acting on a workspace.
        workspace_ix: Option<usize>,
    },
    /// Emitted when the user confirms purging SQLite database data for a project or workspace.
    ConfirmManageDatabase {
        /// Index of the target project.
        project_ix: usize,
        /// Optional workspace index when acting on a workspace.
        workspace_ix: Option<usize>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModalStep {
    SelectProject,
    Action(usize),
}

/// Centered modal floating window for project actions
/// (`New source file`, `Add language`, and `Add target`), positioned identically to the command palette.
pub struct ProjectActionModal {
    focus_handle: FocusHandle,
    kind: ProjectActionKind,
    step: ModalStep,
    allow_back: bool,
    projects: Vec<ProjectOption>,
    selected_project_pos: usize,
    project_scroll: ScrollHandle,
    file_name_input: Entity<InputState>,
    file_type_select: Entity<SelectState<SearchableVec<SourceFileTypeOption>>>,
    selected_file_ext: String,
    file_error: Option<String>,
    language_search_input: Entity<InputState>,
    filtered_locales: Vec<&'static SupportedLocale>,
    selected_language_ix: usize,
    language_list_state: ListState,
    target_search_input: Entity<InputState>,
    filtered_targets: Vec<(TargetFormat, String)>,
    selected_target_ix: usize,
    target_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProjectActionModalEvent> for ProjectActionModal {}

impl Focusable for ProjectActionModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ProjectActionModal {
    /// Creates a new project action modal with initialized input and list states.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let file_name_input = cx.new(|cx| InputState::new(window, cx));
        let file_sub = cx.subscribe_in(&file_name_input, window, Self::on_file_input_event);

        let initial_file_types = new_source_file_type_options("mf2");
        let file_type_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(initial_file_types),
                Some(IndexPath::default()),
                window,
                cx,
            )
        });
        let file_type_sub = cx.subscribe_in(
            &file_type_select,
            window,
            |this, _state, event: &SelectEvent<SearchableVec<SourceFileTypeOption>>, window, cx| {
                if let SelectEvent::Confirm(Some(ext)) = event {
                    this.set_selected_file_ext(ext.as_ref(), window, cx);
                }
            },
        );

        let lang_placeholder = t(keys::TREE_ADD_LOCALE_SEARCH_PLACEHOLDER);
        let language_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(lang_placeholder));
        let lang_sub = cx.subscribe_in(
            &language_search_input,
            window,
            Self::on_language_search_event,
        );

        let target_placeholder = t(keys::TREE_ADD_TARGET_SEARCH_PLACEHOLDER);
        let target_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(target_placeholder));
        let target_sub =
            cx.subscribe_in(&target_search_input, window, Self::on_target_search_event);

        let initial_locales = filtered_locales("");
        let initial_locales_len = initial_locales.len();
        Self {
            focus_handle: cx.focus_handle(),
            kind: ProjectActionKind::NewSourceFile,
            step: ModalStep::SelectProject,
            allow_back: true,
            projects: Vec::new(),
            selected_project_pos: 0,
            project_scroll: ScrollHandle::new(),
            file_name_input,
            file_type_select,
            selected_file_ext: "mf2".to_string(),
            file_error: None,
            language_search_input,
            filtered_locales: initial_locales,
            selected_language_ix: 0,
            language_list_state: ListState::new(
                initial_locales_len,
                ListAlignment::Top,
                px(LIST_OVERDRAW_PX),
            ),
            target_search_input,
            filtered_targets: sorted_filtered_target_formats(""),
            selected_target_ix: 0,
            target_scroll: ScrollHandle::new(),
            _subscriptions: vec![file_sub, file_type_sub, lang_sub, target_sub],
        }
    }

    /// Opens the modal on Step 1 (Select Project / Workspace) for `kind`.
    pub fn open(
        &mut self,
        kind: ProjectActionKind,
        projects: Vec<ProjectOption>,
        active_project_ix: Option<usize>,
        active_workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.kind = kind;
        self.step = ModalStep::SelectProject;
        self.allow_back = true;
        self.selected_project_pos = active_workspace_ix
            .and_then(|active_ws| {
                projects
                    .iter()
                    .position(|p| p.workspace_ix == Some(active_ws) && p.is_selectable_for(kind))
            })
            .or_else(|| {
                active_project_ix.and_then(|active| {
                    projects.iter().position(|p| {
                        p.workspace_ix.is_none()
                            && p.project_ix == active
                            && p.is_selectable_for(kind)
                    })
                })
            })
            .or_else(|| projects.iter().position(|p| p.is_selectable_for(kind)))
            .unwrap_or(0);
        self.projects = projects;
        self.file_error = None;
        self.project_scroll
            .scroll_to_item(self.selected_project_pos);
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Opens the modal directly on Step 2 for a known project (or workspace scope),
    /// skipping project selection (used by tree view context menu actions).
    pub fn open_for_project(
        &mut self,
        kind: ProjectActionKind,
        project: ProjectOption,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.kind = kind;
        self.allow_back = false;
        self.projects = vec![project];
        self.selected_project_pos = 0;
        self.file_error = None;
        self.enter_action_step_unchecked(0, window, cx);
    }

    /// Sets an inline validation error message on the New Source File step.
    pub fn set_file_error(&mut self, err: Option<String>, cx: &mut Context<Self>) {
        self.file_error = err;
        cx.notify();
    }

    /// Returns which action kind is currently loaded (for tests).
    pub fn kind(&self) -> ProjectActionKind {
        self.kind
    }

    /// Returns whether the modal is currently on Step 1 (project selection).
    pub fn is_selecting_project(&self) -> bool {
        matches!(self.step, ModalStep::SelectProject)
    }

    fn current_project(&self) -> Option<&ProjectOption> {
        let ModalStep::Action(pos) = self.step else {
            return None;
        };
        self.projects.get(pos)
    }

    fn enter_action_step(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(proj) = self.projects.get(pos) else {
            return;
        };
        if !proj.is_selectable_for(self.kind) {
            return;
        }
        self.enter_action_step_unchecked(pos, window, cx);
    }

    fn enter_action_step_unchecked(
        &mut self,
        pos: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.projects.get(pos).cloned() else {
            return;
        };
        self.step = ModalStep::Action(pos);
        self.file_error = None;

        match self.kind {
            ProjectActionKind::NewSourceFile => {
                self.selected_file_ext = proj.source_ext.clone();
                let options = new_source_file_type_options(&proj.source_ext);
                self.file_type_select.update(cx, |sel, cx| {
                    sel.set_items(SearchableVec::new(options), window, cx);
                    sel.set_selected_index(Some(IndexPath::default()), window, cx);
                });
                let placeholder = tf(
                    keys::DIALOG_NEW_FILE_PLACEHOLDER,
                    &[("ext", proj.source_ext.as_str().into())],
                );
                self.file_name_input.update(cx, |input, cx| {
                    input.set_placeholder(placeholder, window, cx);
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
            }
            ProjectActionKind::NewFolder => {
                let placeholder = t(keys::DIALOG_NEW_FOLDER_PLACEHOLDER);
                self.file_name_input.update(cx, |input, cx| {
                    input.set_placeholder(placeholder, window, cx);
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
            }
            ProjectActionKind::AddLanguage => {
                self.filtered_locales = filtered_locales("");
                self.selected_language_ix = 0;
                self.language_list_state.reset(self.filtered_locales.len());
                self.language_search_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
            }
            ProjectActionKind::AddTarget => {
                self.filtered_targets = sorted_filtered_target_formats("");
                self.selected_target_ix = 0;
                self.target_scroll.scroll_to_item(0);
                self.target_search_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
            }
            ProjectActionKind::EnforceProtectedTerms
            | ProjectActionKind::SyncMissingKeys
            | ProjectActionKind::UpdateTranslations
            | ProjectActionKind::RemoveStaleKeys
            | ProjectActionKind::ManageDatabase => {
                self.focus_handle.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn return_to_project_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = ModalStep::SelectProject;
        self.file_error = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(ProjectActionModalEvent::Closed);
        cx.notify();
    }

    /// Selects the file extension used when creating a new source file.
    pub fn set_selected_file_ext(
        &mut self,
        ext: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_file_ext = ext.to_string();
        let placeholder = tf(keys::DIALOG_NEW_FILE_PLACEHOLDER, &[("ext", ext.into())]);
        self.file_name_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
        cx.notify();
    }

    fn submit_new_file(&mut self, cx: &mut Context<Self>) {
        let Some(proj) = self.current_project().cloned() else {
            return;
        };
        let raw_name = self.file_name_input.read(cx).value().to_string();
        let ext = if self.selected_file_ext.is_empty() {
            proj.source_ext.clone()
        } else {
            self.selected_file_ext.clone()
        };
        cx.emit(ProjectActionModalEvent::SubmitNewSourceFile {
            project_ix: proj.project_ix,
            locale: proj.source_locale,
            raw_name,
            ext,
        });
    }

    fn submit_new_folder(&mut self, cx: &mut Context<Self>) {
        let Some(proj) = self.current_project().cloned() else {
            return;
        };
        let raw_name = self.file_name_input.read(cx).value().to_string();
        cx.emit(ProjectActionModalEvent::SubmitNewFolder {
            project_ix: proj.project_ix,
            locale: proj.source_locale,
            raw_name,
        });
    }

    fn select_language_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(proj) = self.current_project().cloned() else {
            return;
        };
        let Some(loc) = self.filtered_locales.get(ix) else {
            return;
        };
        if proj.used_locales.contains(&loc.tag.to_ascii_lowercase()) {
            return;
        }
        cx.emit(ProjectActionModalEvent::SelectLanguage {
            project_ix: proj.project_ix,
            workspace_ix: proj.workspace_ix,
            tag: loc.tag.to_string(),
        });
    }

    fn select_target_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(proj) = self.current_project().cloned() else {
            return;
        };
        let Some(&(format, _)) = self.filtered_targets.get(ix) else {
            return;
        };
        if proj.used_targets.contains(&format) {
            return;
        }
        cx.emit(ProjectActionModalEvent::SelectOutputTarget {
            project_ix: proj.project_ix,
            format,
        });
    }

    fn on_file_input_event(
        &mut self,
        _state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                if self.file_error.is_some() {
                    self.file_error = None;
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } if self.kind == ProjectActionKind::NewSourceFile => {
                self.submit_new_file(cx);
            }
            InputEvent::PressEnter { .. } if self.kind == ProjectActionKind::NewFolder => {
                self.submit_new_folder(cx);
            }
            _ => {}
        }
    }

    fn on_language_search_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let query = state.read(cx).value().to_string();
        self.filtered_locales = filtered_locales(&query);
        self.selected_language_ix = 0;
        self.language_list_state.reset(self.filtered_locales.len());
        cx.notify();
    }

    fn on_target_search_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let query = state.read(cx).value().to_string();
        self.filtered_targets = sorted_filtered_target_formats(&query);
        self.selected_target_ix = 0;
        self.target_scroll.scroll_to_item(0);
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.function {
            return;
        }

        if event.keystroke.key.as_str() == "escape" {
            self.cancel(cx);
            cx.stop_propagation();
            return;
        }

        match (self.step, self.kind) {
            (ModalStep::SelectProject, _) => self.handle_project_list_key(event, window, cx),
            (ModalStep::Action(_), ProjectActionKind::AddLanguage) => {
                self.handle_language_list_key(event, cx);
            }
            (ModalStep::Action(_), ProjectActionKind::AddTarget) => {
                self.handle_target_list_key(event, cx);
            }
            (ModalStep::Action(_), ProjectActionKind::NewSourceFile)
            | (ModalStep::Action(_), ProjectActionKind::NewFolder)
            | (ModalStep::Action(_), ProjectActionKind::EnforceProtectedTerms)
            | (ModalStep::Action(_), ProjectActionKind::SyncMissingKeys)
            | (ModalStep::Action(_), ProjectActionKind::UpdateTranslations)
            | (ModalStep::Action(_), ProjectActionKind::RemoveStaleKeys)
            | (ModalStep::Action(_), ProjectActionKind::ManageDatabase) => {}
        }
    }

    fn handle_language_list_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let len = self.filtered_locales.len();
        if len == 0 {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => {
                self.selected_language_ix = step_selection(self.selected_language_ix, 1, len);
                self.language_list_state
                    .scroll_to_reveal_item(self.selected_language_ix);
                cx.notify();
                cx.stop_propagation();
            }
            "up" => {
                self.selected_language_ix = step_selection(self.selected_language_ix, -1, len);
                self.language_list_state
                    .scroll_to_reveal_item(self.selected_language_ix);
                cx.notify();
                cx.stop_propagation();
            }
            "enter" => {
                self.select_language_at(self.selected_language_ix, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn handle_project_list_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.projects.len();
        if len == 0 {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => {
                self.selected_project_pos = step_selection(self.selected_project_pos, 1, len);
                self.project_scroll
                    .scroll_to_item(self.selected_project_pos);
                cx.notify();
                cx.stop_propagation();
            }
            "up" => {
                self.selected_project_pos = step_selection(self.selected_project_pos, -1, len);
                self.project_scroll
                    .scroll_to_item(self.selected_project_pos);
                cx.notify();
                cx.stop_propagation();
            }
            "enter" => {
                self.enter_action_step(self.selected_project_pos, window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn handle_target_list_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let len = self.filtered_targets.len();
        if len == 0 {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => {
                self.selected_target_ix = step_selection(self.selected_target_ix, 1, len);
                self.target_scroll.scroll_to_item(self.selected_target_ix);
                cx.notify();
                cx.stop_propagation();
            }
            "up" => {
                self.selected_target_ix = step_selection(self.selected_target_ix, -1, len);
                self.target_scroll.scroll_to_item(self.selected_target_ix);
                cx.notify();
                cx.stop_propagation();
            }
            "enter" => {
                self.select_target_at(self.selected_target_ix, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn header_title(&self) -> String {
        match (self.step, self.kind) {
            (ModalStep::SelectProject, ProjectActionKind::NewSourceFile) => {
                t(keys::MODAL_SELECT_PROJECT_NEW_FILE)
            }
            (ModalStep::SelectProject, ProjectActionKind::NewFolder) => {
                t(keys::MODAL_SELECT_PROJECT_NEW_FOLDER)
            }
            (ModalStep::SelectProject, ProjectActionKind::AddLanguage) => {
                t(keys::MODAL_SELECT_PROJECT_ADD_LANGUAGE)
            }
            (ModalStep::SelectProject, ProjectActionKind::AddTarget) => {
                t(keys::MODAL_SELECT_PROJECT_ADD_TARGET)
            }
            (ModalStep::SelectProject, ProjectActionKind::EnforceProtectedTerms) => {
                t(keys::MODAL_SELECT_PROJECT_ENFORCE_PROTECTED)
            }
            (ModalStep::SelectProject, ProjectActionKind::SyncMissingKeys) => {
                t(keys::MODAL_SELECT_PROJECT_SYNC_KEYS)
            }
            (ModalStep::SelectProject, ProjectActionKind::UpdateTranslations) => {
                t(keys::MODAL_UPDATE_TRANSLATIONS_TITLE)
            }
            (ModalStep::SelectProject, ProjectActionKind::RemoveStaleKeys) => {
                t(keys::MODAL_SELECT_PROJECT_REMOVE_STALE)
            }
            (ModalStep::SelectProject, ProjectActionKind::ManageDatabase) => {
                t(keys::MODAL_SELECT_PROJECT_MANAGE_DATABASE)
            }
            (ModalStep::Action(_), ProjectActionKind::NewSourceFile) => {
                let locale = self
                    .current_project()
                    .map(|p| p.source_locale.as_str())
                    .unwrap_or_default();
                tf(keys::DIALOG_NEW_FILE_TITLE, &[("locale", locale.into())])
            }
            (ModalStep::Action(_), ProjectActionKind::NewFolder) => {
                let project = self
                    .current_project()
                    .map(|p| p.display_name.as_str())
                    .unwrap_or_default();
                tf(keys::MODAL_NEW_FOLDER_TITLE, &[("project", project.into())])
            }
            (ModalStep::Action(_), ProjectActionKind::AddLanguage) => {
                let project = self
                    .current_project()
                    .map(|p| p.display_name.as_str())
                    .unwrap_or_default();
                tf(
                    keys::MODAL_ADD_LANGUAGE_TITLE,
                    &[("project", project.into())],
                )
            }
            (ModalStep::Action(_), ProjectActionKind::AddTarget) => {
                let project = self
                    .current_project()
                    .map(|p| p.display_name.as_str())
                    .unwrap_or_default();
                tf(keys::MODAL_ADD_TARGET_TITLE, &[("project", project.into())])
            }
            (ModalStep::Action(_), ProjectActionKind::EnforceProtectedTerms) => {
                let project = self
                    .current_project()
                    .map(|p| p.display_name.as_str())
                    .unwrap_or_default();
                tf(
                    keys::MODAL_ENFORCE_PROTECTED_TITLE,
                    &[("project", project.into())],
                )
            }
            (ModalStep::Action(_), ProjectActionKind::SyncMissingKeys) => {
                let project = self
                    .current_project()
                    .map(|p| p.display_name.as_str())
                    .unwrap_or_default();
                tf(keys::MODAL_SYNC_KEYS_TITLE, &[("project", project.into())])
            }
            (ModalStep::Action(_), ProjectActionKind::UpdateTranslations) => {
                let project = self
                    .current_project()
                    .map(|p| p.display_name.as_str())
                    .unwrap_or_default();
                tf(
                    keys::MODAL_UPDATE_TRANSLATIONS_CONFIRM_SUBTITLE,
                    &[("project", project.into())],
                )
            }
            (ModalStep::Action(_), ProjectActionKind::RemoveStaleKeys) => {
                let project = self
                    .current_project()
                    .map(|p| p.display_name.as_str())
                    .unwrap_or_default();
                tf(
                    keys::MODAL_REMOVE_STALE_TITLE,
                    &[("project", project.into())],
                )
            }
            (ModalStep::Action(_), ProjectActionKind::ManageDatabase) => {
                let project = self
                    .current_project()
                    .map(|p| p.display_name.as_str())
                    .unwrap_or_default();
                tf(
                    keys::MODAL_MANAGE_DATABASE_TITLE,
                    &[("project", project.into())],
                )
            }
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let show_back = self.allow_back && matches!(self.step, ModalStep::Action(_));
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
                    .gap_1p5()
                    .min_w_0()
                    .when(show_back, |row| {
                        row.child(with_tooltip(
                            "project-action-back-tip",
                            t(keys::TOOLTIP_MODAL_BACK),
                            Button::new("project-action-back-btn")
                                .accessibility_id("project-action-modal.back")
                                .accessibility_label(t(keys::TOOLTIP_MODAL_BACK))
                                .ghost()
                                .xsmall()
                                .icon(IconName::ArrowLeft)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.return_to_project_selection(window, cx);
                                })),
                        ))
                    })
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(self.header_title()),
                    ),
            )
            .child(with_tooltip(
                "project-action-close-tip",
                t(keys::TOOLTIP_MODAL_CLOSE),
                Button::new("project-action-close-btn")
                    .accessibility_id("project-action-modal.close")
                    .accessibility_label(t(keys::TOOLTIP_MODAL_CLOSE))
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel(cx);
                    })),
            ))
    }

    fn render_no_projects_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .id("project-action-empty")
            .test_support()
            .accessibility_id("project-action-modal.empty")
            .px_5()
            .py_8()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                Icon::new(IconName::FolderOpen)
                    .size_6()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::MODAL_NO_OPEN_PROJECTS)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::MODAL_NO_OPEN_PROJECTS_HINT)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_1()
                    .child(
                        Button::new("project-action-empty-new-btn")
                            .accessibility_id("project-action-modal.empty.new-project")
                            .small()
                            .primary()
                            .icon(IconName::Plus)
                            .label(t(keys::EDITOR_EMPTY_NEW_BTN))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ProjectActionModalEvent::NewProject);
                            })),
                    )
                    .child(
                        Button::new("project-action-empty-open-btn")
                            .accessibility_id("project-action-modal.empty.open-project")
                            .small()
                            .outline()
                            .icon(IconName::FolderOpen)
                            .label(t(keys::EDITOR_EMPTY_OPEN_BTN))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ProjectActionModalEvent::OpenProject);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_project_row(
        &self,
        pos: usize,
        proj: &ProjectOption,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_selected = pos == self.selected_project_pos;
        let selectable = proj.is_selectable_for(self.kind);
        let is_workspace = proj.workspace_ix.is_some();
        let is_enforce = self.kind == ProjectActionKind::EnforceProtectedTerms;
        let is_sync_keys = matches!(
            self.kind,
            ProjectActionKind::SyncMissingKeys | ProjectActionKind::UpdateTranslations
        );
        let is_remove_stale = self.kind == ProjectActionKind::RemoveStaleKeys;
        let enforce_count = proj.enforceable_protected.translations;
        let sync_missing = proj.sync_keys.missing_keys;
        let sync_extra = proj.sync_keys.extra_keys;
        let stale_count = proj.stale_keys.stale_keys;
        let row_id = SharedString::from(format!("project-action-project-{pos}"));
        let a11y_id = if let Some(ws_ix) = proj.workspace_ix {
            format!("project-action-modal.workspace.{ws_ix}")
        } else {
            format!("project-action-modal.project.{pos}")
        };
        let label = SharedString::from(proj.display_name.clone());
        let locale_tag = proj.source_locale.clone();
        let unconfigured = !proj.is_configured;
        let icon = if is_workspace {
            IconName::Boxes
        } else {
            IconName::Languages
        };

        h_flex()
            .id(row_id)
            .test_support()
            .accessibility_id(a11y_id)
            .aria_label(label.clone())
            .w_full()
            .when(proj.indent_level == 0, |row| row.px_2p5())
            .when(proj.indent_level > 0, |row| {
                row.pl(px(28.0 * f32::from(proj.indent_level))).pr_2p5()
            })
            .py_2()
            .rounded(cx.theme().radius)
            .items_center()
            .justify_between()
            .gap_3()
            .when(selectable, |row| row.cursor_pointer())
            .when(!selectable, |row| row.opacity(0.5))
            .when(is_selected && selectable, |row| {
                row.bg(cx.theme().list_active)
                    .text_color(cx.theme().foreground)
            })
            .when(!is_selected && selectable, |row| {
                row.text_color(cx.theme().popover_foreground)
                    .hover(|s| s.bg(cx.theme().list_hover))
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if selectable && this.selected_project_pos != pos {
                    this.selected_project_pos = pos;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.enter_action_step(pos, window, cx);
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2p5()
                    .child(
                        Icon::new(icon)
                            .size_4()
                            .text_color(if is_selected && selectable {
                                cx.theme().primary
                            } else {
                                cx.theme().muted_foreground
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .when(is_workspace, |d| d.font_medium())
                            .truncate()
                            .child(label),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .when(unconfigured, |row| {
                        row.child(
                            Tag::warning()
                                .small()
                                .outline()
                                .child(t(keys::MODAL_PROJECT_NOT_CONFIGURED)),
                        )
                    })
                    .when(!unconfigured && is_enforce && enforce_count > 0, |row| {
                        row.child(Tag::warning().small().outline().child(tf(
                            keys::MODAL_ENFORCE_PROTECTED_COUNT,
                            &[("count", (enforce_count as i64).into())],
                        )))
                    })
                    .when(!unconfigured && is_enforce && enforce_count == 0, |row| {
                        row.child(
                            Tag::secondary()
                                .small()
                                .child(t(keys::MODAL_ENFORCE_PROTECTED_NONE)),
                        )
                    })
                    .when(!unconfigured && is_sync_keys && sync_missing > 0, |row| {
                        row.child(Tag::warning().small().outline().child(tf(
                            keys::MODAL_SYNC_KEYS_MISSING_TAG,
                            &[("count", (sync_missing as i64).into())],
                        )))
                    })
                    .when(!unconfigured && is_sync_keys && sync_extra > 0, |row| {
                        row.child(Tag::danger().small().outline().child(tf(
                            keys::MODAL_SYNC_KEYS_DELETE_TAG,
                            &[("count", (sync_extra as i64).into())],
                        )))
                    })
                    .when(
                        !unconfigured && is_sync_keys && sync_missing == 0 && sync_extra == 0,
                        |row| {
                            row.child(
                                Tag::secondary()
                                    .small()
                                    .child(t(keys::MODAL_SYNC_KEYS_IN_SYNC)),
                            )
                        },
                    )
                    .when(!unconfigured && is_remove_stale && stale_count > 0, |row| {
                        row.child(Tag::danger().small().outline().child(tf(
                            keys::MODAL_REMOVE_STALE_TAG,
                            &[("count", (stale_count as i64).into())],
                        )))
                    })
                    .when(
                        !unconfigured && is_remove_stale && stale_count == 0,
                        |row| {
                            row.child(
                                Tag::secondary()
                                    .small()
                                    .child(t(keys::MODAL_REMOVE_STALE_NONE)),
                            )
                        },
                    )
                    .when(
                        !unconfigured
                            && !is_enforce
                            && !is_sync_keys
                            && !is_remove_stale
                            && !locale_tag.is_empty(),
                        |row| row.child(Tag::secondary().small().child(locale_tag)),
                    ),
            )
            .into_any_element()
    }

    fn render_project_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.projects.is_empty() {
            return self.render_no_projects_empty(cx);
        }

        let mut rows = Vec::with_capacity(self.projects.len());
        for (pos, proj) in self.projects.iter().enumerate() {
            rows.push(self.render_project_row(pos, proj, cx));
        }

        v_flex()
            .id("project-action-project-list")
            .accessibility_id("project-action-modal.project-list")
            .max_h(px(LIST_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .track_scroll(&self.project_scroll)
            .p_1p5()
            .gap_0p5()
            .children(rows)
            .into_any_element()
    }

    fn render_new_source_file_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let default_ext = self
            .current_project()
            .map(|p| p.source_ext.as_str())
            .unwrap_or("mf2");
        let selected_ext = if self.selected_file_ext.is_empty() {
            default_ext
        } else {
            self.selected_file_ext.as_str()
        };
        let hint = tf(keys::DIALOG_NEW_FILE_HINT, &[("ext", selected_ext.into())]);
        let modal_cancel = cx.entity().clone();
        let modal_create = cx.entity().clone();

        v_flex()
            .id("project-action-new-file-body")
            .test_support()
            .p_3()
            .gap_3()
            .child(render_new_file_form_body(
                &self.file_name_input,
                hint,
                self.file_error.clone(),
                cx,
            ))
            .child(render_file_type_dropdown(&self.file_type_select, cx))
            .child(render_new_file_form_footer(
                move |_, cx| {
                    modal_cancel.update(cx, |m, cx| m.cancel(cx));
                },
                move |_, cx| {
                    modal_create.update(cx, |m, cx| m.submit_new_file(cx));
                },
            ))
            .into_any_element()
    }

    fn render_new_folder_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let modal_cancel = cx.entity().clone();
        let modal_create = cx.entity().clone();

        v_flex()
            .id("project-action-new-folder-body")
            .test_support()
            .p_3()
            .gap_3()
            .child(
                v_flex()
                    .gap_2()
                    .py_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::DIALOG_NEW_FOLDER_LABEL)),
                    )
                    .child(
                        Input::new(&self.file_name_input)
                            .accessibility_id("dialog.new-folder.name")
                            .aria_label(t(keys::DIALOG_NEW_FOLDER_LABEL))
                            .small(),
                    )
                    .when_some(self.file_error.clone(), |col, err| {
                        col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("new-folder-cancel-btn")
                            .accessibility_id("dialog.new-folder.cancel")
                            .small()
                            .outline()
                            .label(t(keys::DIALOG_CANCEL_BTN))
                            .on_click(move |_, _, cx| {
                                modal_cancel.update(cx, |m, cx| m.cancel(cx));
                            }),
                    )
                    .child(
                        Button::new("new-folder-create-btn")
                            .accessibility_id("dialog.new-folder.create")
                            .small()
                            .primary()
                            .icon(IconName::FolderPlus)
                            .label(t(keys::DIALOG_NEW_FILE_BTN))
                            .on_click(move |_, _, cx| {
                                modal_create.update(cx, |m, cx| m.submit_new_folder(cx));
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_virtual_language_row(
        &self,
        ix: usize,
        used: &HashSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(&loc) = self.filtered_locales.get(ix) else {
            return div().into_any_element();
        };
        let is_configured = used.contains(&loc.tag.to_ascii_lowercase());
        let is_first = ix == 0;
        let is_last = ix + 1 == self.filtered_locales.len();
        div()
            .w_full()
            .px_1p5()
            .when(is_first, |el| el.pt_1p5())
            .pb(if is_last { px(6.) } else { px(2.) })
            .child(self.render_language_row(ix, loc, is_configured, cx))
            .into_any_element()
    }

    fn render_language_row(
        &self,
        ix: usize,
        loc: &'static SupportedLocale,
        is_configured: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_selected = ix == self.selected_language_ix;
        let row_id = SharedString::from(format!("project-action-language-{}", loc.tag));
        let a11y_id = format!("project-action-modal.language.{}", loc.tag);
        let label_shared = SharedString::from(format_locale_menu_label(loc));

        h_flex()
            .id(row_id)
            .test_support()
            .accessibility_id(a11y_id)
            .aria_label(label_shared.clone())
            .w_full()
            .px_2p5()
            .py_2()
            .rounded(cx.theme().radius)
            .items_center()
            .justify_between()
            .gap_3()
            .when(!is_configured, |row| row.cursor_pointer())
            .when(is_configured, |row| row.opacity(0.5))
            .when(is_selected && !is_configured, |row| {
                row.bg(cx.theme().list_active)
                    .text_color(cx.theme().foreground)
            })
            .when(!is_selected && !is_configured, |row| {
                row.text_color(cx.theme().popover_foreground)
                    .hover(|s| s.bg(cx.theme().list_hover))
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if !is_configured && this.selected_language_ix != ix {
                    this.selected_language_ix = ix;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_language_at(ix, cx);
            }))
            .child(div().text_sm().truncate().child(label_shared))
            .when(is_configured, |row| {
                row.child(
                    Tag::secondary()
                        .small()
                        .child(t(keys::MODAL_TARGET_ALREADY_ADDED)),
                )
            })
            .into_any_element()
    }

    fn render_add_language_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let used = self
            .current_project()
            .map(|p| &p.used_locales)
            .cloned()
            .unwrap_or_default();

        let list = if self.filtered_locales.is_empty() {
            div()
                .px_4()
                .py_8()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::TREE_ADD_LOCALE_SEARCH_EMPTY))
                .into_any_element()
        } else {
            let list_h =
                (self.filtered_locales.len() as f32 * 36.0 + 12.0).clamp(48.0, LIST_MAX_HEIGHT_PX);
            let view = cx.entity().clone();
            div()
                .id("project-action-language-list")
                .accessibility_id("project-action-modal.language-list")
                .relative()
                .w_full()
                .h(px(list_h))
                .child(
                    list(self.language_list_state.clone(), move |ix, _window, cx| {
                        let used = used.clone();
                        view.update(cx, |this, cx| {
                            this.render_virtual_language_row(ix, &used, cx)
                        })
                    })
                    .size_full(),
                )
                .vertical_scrollbar(&self.language_list_state)
                .into_any_element()
        };

        v_flex()
            .id("project-action-add-language-body")
            .test_support()
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Input::new(&self.language_search_input)
                            .accessibility_id("project-action-modal.language-search")
                            .aria_label(t(keys::TOOLTIP_TREE_ADD_LOCALE_SEARCH))
                            .prefix(
                                Icon::new(IconName::Search)
                                    .size_4()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .appearance(false)
                            .p_0(),
                    ),
            )
            .child(list)
            .into_any_element()
    }

    fn render_target_row(
        &self,
        ix: usize,
        format: TargetFormat,
        label: &str,
        is_configured: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_selected = ix == self.selected_target_ix;
        let row_id = SharedString::from(format!("project-action-target-{}", format.default_id()));
        let a11y_id = format!("project-action-modal.target.{}", format.default_id());
        let label_shared = SharedString::from(label.to_string());

        h_flex()
            .id(row_id)
            .test_support()
            .accessibility_id(a11y_id)
            .aria_label(label_shared.clone())
            .w_full()
            .px_2p5()
            .py_2()
            .rounded(cx.theme().radius)
            .items_center()
            .justify_between()
            .gap_3()
            .when(!is_configured, |row| row.cursor_pointer())
            .when(is_configured, |row| row.opacity(0.5))
            .when(is_selected && !is_configured, |row| {
                row.bg(cx.theme().list_active)
                    .text_color(cx.theme().foreground)
            })
            .when(!is_selected && !is_configured, |row| {
                row.text_color(cx.theme().popover_foreground)
                    .hover(|s| s.bg(cx.theme().list_hover))
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if !is_configured && this.selected_target_ix != ix {
                    this.selected_target_ix = ix;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_target_at(ix, cx);
            }))
            .child(div().text_sm().truncate().child(label_shared))
            .when(is_configured, |row| {
                row.child(
                    Tag::secondary()
                        .small()
                        .child(t(keys::MODAL_TARGET_ALREADY_ADDED)),
                )
            })
            .into_any_element()
    }

    fn render_add_target_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let used = self
            .current_project()
            .map(|p| &p.used_targets)
            .cloned()
            .unwrap_or_default();

        let list = if self.filtered_targets.is_empty() {
            div()
                .px_4()
                .py_8()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::TREE_ADD_TARGET_SEARCH_EMPTY))
                .into_any_element()
        } else {
            let mut rows = Vec::with_capacity(self.filtered_targets.len());
            for (ix, (fmt, label)) in self.filtered_targets.iter().enumerate() {
                rows.push(self.render_target_row(ix, *fmt, label, used.contains(fmt), cx));
            }
            v_flex()
                .id("project-action-target-list")
                .accessibility_id("project-action-modal.target-list")
                .max_h(px(LIST_MAX_HEIGHT_PX))
                .overflow_y_scroll()
                .track_scroll(&self.target_scroll)
                .p_1p5()
                .gap_0p5()
                .children(rows)
                .into_any_element()
        };

        v_flex()
            .id("project-action-add-target-body")
            .test_support()
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Input::new(&self.target_search_input)
                            .accessibility_id("project-action-modal.target-search")
                            .aria_label(t(keys::TOOLTIP_TREE_ADD_TARGET_SEARCH))
                            .prefix(
                                Icon::new(IconName::Search)
                                    .size_4()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .appearance(false)
                            .p_0(),
                    ),
            )
            .child(list)
            .into_any_element()
    }

    fn confirm_enforce_protected(&mut self, cx: &mut Context<Self>) {
        let Some(proj) = self.current_project().cloned() else {
            return;
        };
        cx.emit(ProjectActionModalEvent::ConfirmEnforceProtectedTerms {
            project_ix: proj.project_ix,
            workspace_ix: proj.workspace_ix,
        });
    }

    fn render_enforce_protected_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(proj) = self.current_project() else {
            return div().into_any_element();
        };
        let stats = proj.enforceable_protected;
        let body = tf(
            keys::MODAL_ENFORCE_PROTECTED_CONFIRM_BODY,
            &[
                ("translations", (stats.translations as i64).into()),
                ("messages", (stats.messages as i64).into()),
                ("locales", (stats.locales as i64).into()),
                ("project", proj.display_name.as_str().into()),
            ],
        );

        v_flex()
            .id("project-action-enforce-protected-step")
            .accessibility_id("project-action-modal.enforce-protected.step")
            .p_4()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(body),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::MODAL_ENFORCE_PROTECTED_CONFIRM_NOTE)),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(with_tooltip(
                        "enforce-protected-cancel-tip",
                        t(keys::TOOLTIP_DIALOG_CANCEL),
                        Button::new("enforce-protected-cancel-btn")
                            .accessibility_id("project-action-modal.enforce-protected.cancel")
                            .small()
                            .outline()
                            .label(t(keys::DIALOG_CANCEL_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel(cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "enforce-protected-confirm-tip",
                        t(keys::TOOLTIP_MODAL_ENFORCE_PROTECTED_CONFIRM),
                        Button::new("enforce-protected-confirm-btn")
                            .accessibility_id("project-action-modal.enforce-protected.confirm")
                            .small()
                            .primary()
                            .icon(IconName::Lock)
                            .label(t(keys::MODAL_ENFORCE_PROTECTED_CONFIRM_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_enforce_protected(cx);
                            })),
                    )),
            )
            .into_any_element()
    }
    fn confirm_sync_missing_keys(&mut self, cx: &mut Context<Self>) {
        let Some(proj) = self.current_project().cloned() else {
            return;
        };
        cx.emit(ProjectActionModalEvent::ConfirmSyncMissingKeys {
            project_ix: proj.project_ix,
            workspace_ix: proj.workspace_ix,
        });
    }

    fn render_sync_missing_keys_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(proj) = self.current_project() else {
            return div().into_any_element();
        };
        let stats = proj.sync_keys;
        let has_deletes = stats.extra_keys > 0;
        let body = format_sync_keys_confirm_body(stats, &proj.display_name);
        let delete_sample = format_extra_key_sample(&proj.extra_key_samples, stats.extra_keys);

        let confirm_btn = Button::new("sync-keys-confirm-btn")
            .accessibility_id("project-action-modal.sync-keys.confirm")
            .small()
            .icon(IconName::RefreshCw)
            .label(t(keys::MODAL_SYNC_KEYS_CONFIRM_BTN))
            .on_click(cx.listener(|this, _, _, cx| {
                this.confirm_sync_missing_keys(cx);
            }));
        let confirm_btn = if has_deletes {
            confirm_btn.danger()
        } else {
            confirm_btn.primary()
        };

        v_flex()
            .id("project-action-sync-keys-step")
            .accessibility_id("project-action-modal.sync-keys.step")
            .p_4()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(body),
            )
            .when(has_deletes, |col| {
                col.child(render_sync_keys_delete_warning(
                    stats.extra_keys,
                    delete_sample,
                    cx,
                ))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::MODAL_SYNC_KEYS_CONFIRM_NOTE)),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(with_tooltip(
                        "sync-keys-cancel-tip",
                        t(keys::TOOLTIP_DIALOG_CANCEL),
                        Button::new("sync-keys-cancel-btn")
                            .accessibility_id("project-action-modal.sync-keys.cancel")
                            .small()
                            .outline()
                            .label(t(keys::DIALOG_CANCEL_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel(cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "sync-keys-confirm-tip",
                        t(keys::TOOLTIP_MODAL_SYNC_KEYS_CONFIRM),
                        confirm_btn,
                    )),
            )
            .into_any_element()
    }

    fn confirm_update_translations(&mut self, cx: &mut Context<Self>) {
        let Some(proj) = self.current_project().cloned() else {
            return;
        };
        cx.emit(ProjectActionModalEvent::ConfirmUpdateTranslations {
            project_ix: proj.project_ix,
            workspace_ix: proj.workspace_ix,
        });
    }

    fn render_update_translations_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(proj) = self.current_project() else {
            return div().into_any_element();
        };
        let stats = proj.sync_keys;
        let has_sync_work = !stats.is_empty();
        let has_deletes = stats.extra_keys > 0;
        let body = if has_sync_work {
            format_sync_keys_confirm_body(stats, &proj.display_name)
        } else {
            tf(
                keys::MODAL_UPDATE_TRANSLATIONS_ALREADY_SYNCED_BODY,
                &[("project", proj.display_name.as_str().into())],
            )
        };
        let delete_sample = format_extra_key_sample(&proj.extra_key_samples, stats.extra_keys);

        let confirm_btn = Button::new("update-translations-confirm-btn")
            .accessibility_id("project-action-modal.update-translations.confirm")
            .small()
            .icon(IconName::Bot)
            .label(t(keys::MODAL_UPDATE_TRANSLATIONS_CONFIRM_BTN))
            .on_click(cx.listener(|this, _, _, cx| {
                this.confirm_update_translations(cx);
            }));
        let confirm_btn = if has_deletes {
            confirm_btn.danger()
        } else {
            confirm_btn.primary()
        };

        v_flex()
            .id("project-action-update-translations-step")
            .test_support()
            .accessibility_id("project-action-modal.update-translations.step")
            .p_4()
            .gap_3()
            .when(has_sync_work, |col| {
                col.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(tf(
                            keys::MODAL_UPDATE_TRANSLATIONS_SYNC_AND_AI_BODY,
                            &[("project", proj.display_name.as_str().into())],
                        )),
                )
            })
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(body),
            )
            .when(has_deletes, |col| {
                col.child(render_sync_keys_delete_warning(
                    stats.extra_keys,
                    delete_sample,
                    cx,
                ))
            })
            .when(has_sync_work, |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::MODAL_UPDATE_TRANSLATIONS_AI_FOLLOWUP)),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(with_tooltip(
                        "update-translations-cancel-tip",
                        t(keys::TOOLTIP_DIALOG_CANCEL),
                        Button::new("update-translations-cancel-btn")
                            .accessibility_id("project-action-modal.update-translations.cancel")
                            .small()
                            .outline()
                            .label(t(keys::DIALOG_CANCEL_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel(cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "update-translations-confirm-tip",
                        t(keys::TOOLTIP_MODAL_UPDATE_TRANSLATIONS_CONFIRM),
                        confirm_btn,
                    )),
            )
            .into_any_element()
    }

    fn confirm_remove_stale_keys(&mut self, cx: &mut Context<Self>) {
        let Some(proj) = self.current_project().cloned() else {
            return;
        };
        cx.emit(ProjectActionModalEvent::ConfirmRemoveStaleKeys {
            project_ix: proj.project_ix,
            workspace_ix: proj.workspace_ix,
        });
    }

    fn render_remove_stale_keys_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(proj) = self.current_project() else {
            return div().into_any_element();
        };
        let stats = proj.stale_keys;
        let body = tf(
            keys::MODAL_REMOVE_STALE_CONFIRM_BODY,
            &[
                ("stale", (stats.stale_keys as i64).into()),
                ("locales", (stats.locales as i64).into()),
                ("project", proj.display_name.as_str().into()),
            ],
        );
        let delete_sample = format_extra_key_sample(&proj.extra_key_samples, stats.stale_keys);

        v_flex()
            .id("project-action-remove-stale-step")
            .accessibility_id("project-action-modal.remove-stale.step")
            .p_4()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(body),
            )
            .child(render_sync_keys_delete_warning(
                stats.stale_keys,
                delete_sample,
                cx,
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::MODAL_REMOVE_STALE_CONFIRM_NOTE)),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(with_tooltip(
                        "remove-stale-cancel-tip",
                        t(keys::TOOLTIP_DIALOG_CANCEL),
                        Button::new("remove-stale-cancel-btn")
                            .accessibility_id("project-action-modal.remove-stale.cancel")
                            .small()
                            .outline()
                            .label(t(keys::DIALOG_CANCEL_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel(cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "remove-stale-confirm-tip",
                        t(keys::TOOLTIP_MODAL_REMOVE_STALE_CONFIRM),
                        Button::new("remove-stale-confirm-btn")
                            .accessibility_id("project-action-modal.remove-stale.confirm")
                            .small()
                            .danger()
                            .icon(IconName::Trash)
                            .label(t(keys::MODAL_REMOVE_STALE_CONFIRM_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_remove_stale_keys(cx);
                            })),
                    )),
            )
            .into_any_element()
    }
    fn confirm_manage_database(&mut self, cx: &mut Context<Self>) {
        let Some(proj) = self.current_project().cloned() else {
            return;
        };
        cx.emit(ProjectActionModalEvent::ConfirmManageDatabase {
            project_ix: proj.project_ix,
            workspace_ix: proj.workspace_ix,
        });
    }

    fn render_manage_database_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(proj) = self.current_project() else {
            return div().into_any_element();
        };
        let body = tf(
            keys::MODAL_MANAGE_DATABASE_CONFIRM_BODY,
            &[("project", proj.display_name.as_str().into())],
        );

        v_flex()
            .id("project-action-manage-database-step")
            .accessibility_id("project-action-modal.manage-database.step")
            .p_4()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(body),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::MODAL_MANAGE_DATABASE_CONFIRM_NOTE)),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(with_tooltip(
                        "manage-database-cancel-tip",
                        t(keys::TOOLTIP_DIALOG_CANCEL),
                        Button::new("manage-database-cancel-btn")
                            .accessibility_id("project-action-modal.manage-database.cancel")
                            .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                            .small()
                            .outline()
                            .label(t(keys::DIALOG_CANCEL_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel(cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "manage-database-confirm-tip",
                        t(keys::TOOLTIP_MODAL_MANAGE_DATABASE_CONFIRM),
                        Button::new("manage-database-confirm-btn")
                            .accessibility_id("project-action-modal.manage-database.confirm")
                            .accessibility_label(t(keys::MODAL_MANAGE_DATABASE_CONFIRM_BTN))
                            .small()
                            .danger()
                            .icon(IconName::Trash)
                            .label(t(keys::MODAL_MANAGE_DATABASE_CONFIRM_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_manage_database(cx);
                            })),
                    )),
            )
            .into_any_element()
    }
}

fn format_sync_keys_confirm_body(stats: SyncKeysStats, project_name: &str) -> String {
    if stats.missing_keys > 0 && stats.extra_keys > 0 {
        tf(
            keys::MODAL_SYNC_KEYS_CONFIRM_ADD_AND_DELETE,
            &[
                ("missing", (stats.missing_keys as i64).into()),
                ("extra", (stats.extra_keys as i64).into()),
                ("locales", (stats.locales as i64).into()),
                ("project", project_name.into()),
            ],
        )
    } else if stats.extra_keys > 0 {
        tf(
            keys::MODAL_SYNC_KEYS_CONFIRM_DELETE_ONLY,
            &[
                ("extra", (stats.extra_keys as i64).into()),
                ("locales", (stats.locales as i64).into()),
                ("project", project_name.into()),
            ],
        )
    } else {
        tf(
            keys::MODAL_SYNC_KEYS_CONFIRM_ADD_ONLY,
            &[
                ("missing", (stats.missing_keys as i64).into()),
                ("locales", (stats.locales as i64).into()),
                ("project", project_name.into()),
            ],
        )
    }
}

fn render_sync_keys_delete_warning(
    extra_count: usize,
    delete_sample: String,
    cx: &App,
) -> AnyElement {
    h_flex()
        .id("project-action-sync-keys-delete-warning")
        .accessibility_id("project-action-modal.sync-keys.delete-warning")
        .items_start()
        .gap_2p5()
        .p_3()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(cx.theme().danger.opacity(0.4))
        .bg(cx.theme().danger.opacity(0.08))
        .child(
            Icon::new(IconName::TriangleAlert)
                .size_4()
                .mt_0p5()
                .text_color(cx.theme().danger),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().danger)
                        .child(tf(
                            keys::MODAL_SYNC_KEYS_DELETE_WARNING_TITLE,
                            &[("count", (extra_count as i64).into())],
                        )),
                )
                .when(!delete_sample.is_empty(), |w| {
                    w.child(div().text_xs().text_color(cx.theme().foreground).child(tf(
                        keys::MODAL_SYNC_KEYS_DELETE_WARNING_BODY,
                        &[("sample", delete_sample.into())],
                    )))
                }),
        )
        .into_any_element()
}

fn format_extra_key_sample(samples: &[String], total_extra: usize) -> String {
    if samples.is_empty() {
        return String::new();
    }
    let joined = samples.join(", ");
    let remaining = total_extra.saturating_sub(samples.len());
    if remaining > 0 {
        tf(
            keys::MODAL_SYNC_KEYS_DELETE_WARNING_MORE,
            &[
                ("sample", joined.into()),
                ("more", (remaining as i64).into()),
            ],
        )
    } else {
        joined
    }
}

impl Render for ProjectActionModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_w = f32::from(window.viewport_size().width);
        let panel_w = MODAL_WIDTH_PX.min((viewport_w - 32.0).max(280.0));

        let body = match (self.step, self.kind) {
            (ModalStep::SelectProject, _) => self.render_project_picker(cx),
            (ModalStep::Action(_), ProjectActionKind::NewSourceFile) => {
                self.render_new_source_file_step(cx)
            }
            (ModalStep::Action(_), ProjectActionKind::NewFolder) => self.render_new_folder_step(cx),
            (ModalStep::Action(_), ProjectActionKind::AddLanguage) => {
                self.render_add_language_step(cx)
            }
            (ModalStep::Action(_), ProjectActionKind::AddTarget) => self.render_add_target_step(cx),
            (ModalStep::Action(_), ProjectActionKind::EnforceProtectedTerms) => {
                self.render_enforce_protected_step(cx)
            }
            (ModalStep::Action(_), ProjectActionKind::SyncMissingKeys) => {
                self.render_sync_missing_keys_step(cx)
            }
            (ModalStep::Action(_), ProjectActionKind::UpdateTranslations) => {
                self.render_update_translations_step(cx)
            }
            (ModalStep::Action(_), ProjectActionKind::RemoveStaleKeys) => {
                self.render_remove_stale_keys_step(cx)
            }
            (ModalStep::Action(_), ProjectActionKind::ManageDatabase) => {
                self.render_manage_database_step(cx)
            }
        };

        div()
            .id("project-action-overlay")
            .accessibility_id("project-action-modal.overlay")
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
                    this.cancel(cx);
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
                    .id("project-action-panel")
                    .test_support()
                    .accessibility_id("project-action-modal.panel")
                    .w(px(panel_w))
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
                    .child(body),
            )
    }
}
