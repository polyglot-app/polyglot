use crate::ai::agent::{AgentEvent, run_turn};
use crate::ai::keystore::{KeySource, KeyStore, build_genai_client};
use crate::ai::prompt::{ProjectContext, system_prompt};
use crate::ai::providers::{
    ProviderInfo, ProviderModels, all_configurable_providers, detect_available_providers,
    load_model_catalog, process_env, provider_label_from_spec,
};
use crate::ai::tools::{ProjectHandle, ToolUiEffect};
use crate::app_menu::{
    BuildProject, ClearRecentProjects, CloseProjectTab, MinimizeWindow, NewProject, NextProjectTab,
    OpenProject, OpenRecentProject, OpenSettings, PrevProjectTab, ToggleAiChatPanel,
    ToggleDiagnosticsPanel, ZoomWindow, abbreviate_home, set_app_menus,
};
use crate::config_editor::{ConfigEditorEvent, ConfigEditorView, unique_target_id};
use crate::highlighter::{PolyglotLanguage, polyglot_highlighter_factory};
use crate::i18n::{keys, source_format_label, t, target_format_label, tf};
use crate::project_summary::{ProjectSummaryEvent, ProjectSummaryView};
use crate::settings::{
    ConfigEditorMode, GuiSettings, SavedActiveDocument, SavedProjectSession, SavedWindowBounds,
    ThemePreference,
};
use crate::themes::ThemePalette;
use crate::workspace_model::{
    ActiveDocument, CompileStatus, OpenPathResult, TreeDescriptor, TreeNodeKind, WorkspaceModel,
    compile_and_write_async, create_empty_project,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::base::actions::{
    Confirm as TreeConfirm, SelectDown as TreeSelectDown, SelectLeft as TreeSelectLeft,
    SelectRight as TreeSelectRight, SelectUp as TreeSelectUp,
};
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_kit::component::input::{
    Editor, EditorState, Enter as InputEnter, Escape as InputEscape, Input, InputEvent, InputState,
    MoveDown as InputMoveDown, MoveUp as InputMoveUp, Position as EditorPosition, Textarea,
    TextareaState,
};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::scroll::{ScrollableElement as _, ScrollableMask};
use gpui_kit::component::select::{
    Select, SelectDelegate, SelectEvent, SelectGroup, SelectItem, SelectState,
};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, InteractiveElementExt as _, Sizable as _,
    Size as ComponentSize, StyleSized as _, StyledExt as _, TitleBar, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, AnyView, App, AppContext as _, Context, Entity, FocusHandle, Focusable,
    Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, PathPromptOptions,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, div, px, rgb, uniform_list,
};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use polyglot_core::{
    AndroidPluralStyle, SUPPORTED_LOCALES, Severity, SpanInfo, SupportedLocale, TargetConfig,
    TargetFormat, seed_target_locale_from_source,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{error, info, warn};

const COMPILE_DEBOUNCE_MS: u64 = 250;
const AI_WATCH_GRACE_MS: u64 = 600;
const SESSION_SAVE_DEBOUNCE_MS: u64 = 300;
const DEFAULT_LEFT_SIDEBAR_WIDTH: f32 = 250.0;
const DEFAULT_AI_PANEL_WIDTH: f32 = 340.0;
const DEFAULT_DIAGNOSTICS_HEIGHT: f32 = 200.0;

/// Serializable AI model item for loading deterministic AI panel state in tests.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, serde::Deserialize)]
pub struct AiModelFixture {
    pub provider_label: String,
    pub model: String,
    pub spec: String,
}

/// Serializable AI provider group for loading deterministic AI panel state in tests.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, serde::Deserialize)]
pub struct AiModelGroupFixture {
    pub title: String,
    pub items: Vec<AiModelFixture>,
}

/// Serializable chat entry for loading deterministic AI panel transcripts in tests.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AiChatEntryFixture {
    User {
        content: String,
    },
    ToolCall {
        call_id: String,
        name: String,
        summary: String,
        #[serde(default)]
        status: String,
        #[serde(default)]
        detail: Option<String>,
    },
    Assistant {
        provider_label: String,
        content: String,
    },
    Notice {
        #[serde(default)]
        is_error: bool,
        content: String,
    },
}

/// Serializable AI panel state (models + transcript) for isolated tests.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, serde::Deserialize)]
pub struct AiChatStateFixture {
    pub selected_model: String,
    pub groups: Vec<AiModelGroupFixture>,
    pub entries: Vec<AiChatEntryFixture>,
}

/// Aborts a spawned Tokio task immediately when the owning GPUI task is dropped (e.g. on Stop).
struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Selectable `provider::model` item inside the grouped model dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ModelOption {
    provider_label: SharedString,
    model: SharedString,
    /// Full `genai` namespaced model specification (`"provider::model"`), or empty if disabled.
    spec: SharedString,
    disabled: bool,
}

impl SelectItem for ModelOption {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        if self.disabled {
            self.model.clone()
        } else {
            SharedString::from(format!("{} · {}", self.provider_label, self.model))
        }
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .text_xs()
            .truncate()
            .text_color(if self.disabled {
                cx.theme().muted_foreground
            } else {
                cx.theme().foreground
            })
            .child(self.model.clone())
    }

    fn value(&self) -> &Self::Value {
        &self.spec
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        self.model.to_lowercase().contains(&q)
            || self.provider_label.to_lowercase().contains(&q)
            || self.spec.to_lowercase().contains(&q)
    }

    fn disabled(&self) -> bool {
        self.disabled
    }
}

/// Grouped searchable model delegate whose non-selectable section headers match the item font size.
struct ModelSelectDelegate {
    groups: Vec<SelectGroup<ModelOption>>,
    matched: Vec<(usize, Vec<usize>)>,
}

impl ModelSelectDelegate {
    fn new(groups: Vec<SelectGroup<ModelOption>>) -> Self {
        let matched = groups
            .iter()
            .enumerate()
            .map(|(ix, group)| (ix, (0..group.items.len()).collect()))
            .collect();
        Self { groups, matched }
    }
}

impl SelectDelegate for ModelSelectDelegate {
    type Item = ModelOption;

    fn sections_count(&self, _: &App) -> usize {
        self.matched.len()
    }

    fn items_count(&self, section: usize) -> usize {
        self.matched.get(section).map_or(0, |(_, rows)| rows.len())
    }

    fn item(&self, ix: IndexPath) -> Option<&Self::Item> {
        let (group_ix, rows) = self.matched.get(ix.section)?;
        let row_ix = *rows.get(ix.row)?;
        self.groups.get(*group_ix)?.items.get(row_ix)
    }

    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        Self::Item: SelectItem<Value = V>,
        V: PartialEq,
    {
        for (section_ix, (group_ix, rows)) in self.matched.iter().enumerate() {
            let Some(group) = self.groups.get(*group_ix) else {
                continue;
            };
            for (row_pos, &row_ix) in rows.iter().enumerate() {
                if group
                    .items
                    .get(row_ix)
                    .is_some_and(|item| item.value() == value)
                {
                    return Some(IndexPath::default().section(section_ix).row(row_pos));
                }
            }
        }
        None
    }

    fn perform_search(&mut self, query: &str, _: &mut Window, _: &mut App) -> Task<()> {
        let q = query.trim().to_lowercase();
        self.matched = self
            .groups
            .iter()
            .enumerate()
            .filter_map(|(ix, group)| {
                if q.is_empty() {
                    return Some((ix, (0..group.items.len()).collect()));
                }
                let rows: Vec<usize> = group
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.matches(query))
                    .map(|(row_ix, _)| row_ix)
                    .collect();
                let title_matches = group.title.to_lowercase().contains(&q);
                if rows.is_empty() && !title_matches {
                    return None;
                }
                let kept = if rows.is_empty() {
                    (0..group.items.len()).collect()
                } else {
                    rows
                };
                Some((ix, kept))
            })
            .collect();
        Task::ready(())
    }

    fn render_section_header(
        &self,
        section: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let (group_ix, _) = self.matched.get(section)?;
        let group = self.groups.get(*group_ix)?;
        Some(
            div()
                .py_0p5()
                .px_2()
                .list_size(ComponentSize::XSmall)
                .text_xs()
                .font_medium()
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(group.title.clone())
                .into_any_element(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolCallStatus {
    Preparing,
    Running,
    Done,
    Error,
}

#[derive(Debug, Clone)]
enum ChatEntry {
    Welcome,
    User {
        content: String,
    },
    Assistant {
        provider_label: SharedString,
        content: String,
        streaming: bool,
        stopped: bool,
    },
    ToolCall {
        call_id: String,
        name: String,
        summary: String,
        status: ToolCallStatus,
        detail: Option<String>,
    },
    Notice {
        is_error: bool,
        content: String,
    },
}

/// Independent AI conversation & background turn state scoped to a single project.
struct ProjectAiSession {
    entries: Vec<ChatEntry>,
    history: Vec<genai::chat::ChatMessage>,
    draft_input: String,
    streaming: bool,
    dirty_uncompiled: bool,
    task: Option<Task<()>>,
    watch_mute_until: Option<Instant>,
}

impl ProjectAiSession {
    fn new() -> Self {
        Self {
            entries: vec![ChatEntry::Welcome],
            history: Vec::new(),
            draft_input: String::new(),
            streaming: false,
            dirty_uncompiled: false,
            task: None,
            watch_mute_until: None,
        }
    }

    fn is_empty_conversation(&self) -> bool {
        self.entries.len() <= 1 && matches!(self.entries.first(), Some(ChatEntry::Welcome))
    }

    fn is_watch_muted(&self) -> bool {
        self.streaming
            || self
                .watch_mute_until
                .is_some_and(|until| Instant::now() < until)
    }

    fn finish_open_assistant_stream(&mut self, stopped: bool) {
        if let Some(ChatEntry::Assistant {
            streaming,
            stopped: entry_stopped,
            ..
        }) = self.entries.last_mut()
            && *streaming
        {
            *streaming = false;
            if stopped {
                *entry_stopped = true;
            }
        }
    }
}

enum TurnChannelMsg {
    Event(AgentEvent),
    History(Vec<genai::chat::ChatMessage>),
}

fn canonical_config_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Main Polyglot localization studio window view supporting multiple open project tabs.
pub struct PolyglotStudio {
    focus_handle: FocusHandle,
    model: WorkspaceModel,
    settings: GuiSettings,
    tree_state: Entity<TreeState>,
    tree_expanded_state: HashMap<String, bool>,
    last_observed_tree_selection: Option<String>,
    suppress_tree_sync: bool,
    project_tabs_scroll: ScrollHandle,
    project_tabs_overflow: bool,
    tree_locale_search: Entity<InputState>,
    tree_locale_popover_project: Option<usize>,
    tree_locale_selected_ix: usize,
    tree_locale_scroll: ScrollHandle,
    node_meta: HashMap<String, TreeNodeKind>,
    source_editor: Entity<EditorState>,
    output_editor: Entity<EditorState>,
    config_editor: Entity<ConfigEditorView>,
    project_summary: Entity<ProjectSummaryView>,
    last_synced_source_text: Option<(PathBuf, String)>,
    force_gui_config_paths: HashSet<PathBuf>,
    show_diagnostics: bool,
    show_ai_chat: bool,
    left_sidebar_width: f32,
    ai_panel_width: f32,
    diagnostics_height: f32,
    pending_output_restore: HashMap<PathBuf, (String, PathBuf)>,
    session_save_task: Option<Task<()>>,
    restoring_session: bool,
    #[cfg(debug_assertions)]
    persist_disabled: bool,
    chat_input: Entity<TextareaState>,
    ai_keystore: Arc<KeyStore>,
    ai_client: genai::Client,
    ai_providers: Vec<ProviderInfo>,
    ai_models_loading: bool,
    ai_has_models: bool,
    model_select: Entity<SelectState<ModelSelectDelegate>>,
    selected_model: Option<String>,
    ai_sessions: HashMap<PathBuf, ProjectAiSession>,
    no_project_ai_session: ProjectAiSession,
    settings_active_tab: usize,
    settings_key_inputs: HashMap<&'static str, Entity<InputState>>,
    settings_provider_search: Option<Entity<InputState>>,
    settings_provider_search_sub: Option<Subscription>,
    settings_key_error: Option<String>,
    file_dialog_error: Option<String>,
    file_dialog_sub: Option<Subscription>,
    tokio_rt: Arc<tokio::runtime::Runtime>,
    compile_tasks: HashMap<PathBuf, Task<()>>,
    model_load_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
    _watcher: Option<RecommendedWatcher>,
    last_self_save: Option<(PathBuf, Instant)>,
    _subscriptions: Vec<Subscription>,
}

impl PolyglotStudio {
    pub fn new(initial_paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = GuiSettings::load();
        let mut studio = Self::build_studio(settings, false, window, cx);
        studio.refresh_ai_models(window, cx);
        studio.restore_saved_session(initial_paths, window, cx);
        studio
    }

    #[cfg(debug_assertions)]
    pub fn new_isolated(
        initial_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_isolated_with_settings(GuiSettings::default(), initial_paths, window, cx)
    }

    #[cfg(debug_assertions)]
    pub fn new_isolated_with_settings(
        settings: GuiSettings,
        initial_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut studio = Self::build_studio(settings, true, window, cx);
        for path in initial_paths {
            if let Err(err) = studio.open_project_path(&path, window, cx) {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "failed to open initial path in isolated studio"
                );
            }
        }
        studio
    }

    pub fn open_project_count(&self) -> usize {
        self.model.projects.len()
    }

    fn build_studio(
        settings: GuiSettings,
        #[cfg_attr(not(debug_assertions), allow(unused_variables))] persist_disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        settings.theme.apply(settings.palette, Some(window), cx);

        let tokio_rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap_or_else(|err| panic!("failed to initialize Tokio runtime: {err}")),
        );

        let tree_state = cx.new(|cx| TreeState::new(cx));
        let source_editor = cx.new(|cx| {
            let mut state =
                EditorState::new(window, cx).default_value(t(keys::EDITOR_PLACEHOLDER_OPEN));
            state.set_highlighter_factory(polyglot_highlighter_factory(), cx);
            state.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            state
        });
        let output_editor = cx.new(|cx| {
            let mut state =
                EditorState::new(window, cx).default_value(t(keys::EDITOR_PLACEHOLDER_OUTPUT));
            state.set_highlighter_factory(polyglot_highlighter_factory(), cx);
            state.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            state
        });
        let config_editor = cx.new(|cx| ConfigEditorView::new(window, cx));
        let project_summary = cx.new(|cx| ProjectSummaryView::new(window, cx));
        let tree_locale_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t(keys::TREE_ADD_LOCALE_SEARCH_PLACEHOLDER))
        });
        let chat_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(t(keys::AI_CHAT_INPUT_PLACEHOLDER))
                .auto_grow(1, 5)
                .submit_on_enter(true)
        });
        #[cfg(debug_assertions)]
        let ai_keystore = if persist_disabled {
            KeyStore::init_in_memory()
        } else {
            KeyStore::init_platform()
        };
        #[cfg(not(debug_assertions))]
        let ai_keystore = KeyStore::init_platform();
        let ai_client = build_genai_client(ai_keystore.clone())
            .unwrap_or_else(|err| panic!("failed to initialize genai client: {err}"));
        #[cfg(debug_assertions)]
        let ai_providers = if persist_disabled {
            Vec::new()
        } else {
            detect_available_providers(&ai_keystore, process_env)
        };
        #[cfg(not(debug_assertions))]
        let ai_providers = detect_available_providers(&ai_keystore, process_env);
        let selected_model = settings.ai_model.clone();
        let model_select = cx.new(|cx| {
            SelectState::new(ModelSelectDelegate::new(Vec::new()), None, window, cx)
                .searchable(true)
        });

        let sub = cx.subscribe_in(&source_editor, window, Self::on_source_editor_event);
        let config_sub = cx.subscribe_in(&config_editor, window, Self::on_config_editor_event);
        let summary_sub = cx.subscribe_in(&project_summary, window, Self::on_project_summary_event);
        let tree_event_sub = cx.subscribe_in(&tree_state, window, Self::on_tree_event);
        let tree_observe_sub = cx.observe_in(&tree_state, window, Self::on_tree_state_changed);
        let tree_locale_search_sub = cx.subscribe_in(
            &tree_locale_search,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.tree_locale_selected_ix = 0;
                    this.tree_locale_scroll.scroll_to_item(0);
                    cx.notify();
                }
            },
        );
        let chat_sub = cx.subscribe_in(&chat_input, window, Self::on_chat_input_event);
        let model_sub = cx.subscribe_in(&model_select, window, Self::on_model_select_event);
        let weak = cx.entity().downgrade();
        let appearance_sub = window.observe_window_appearance(move |window, cx| {
            let _ = weak.update(cx, |studio, cx| {
                if studio.settings.theme == ThemePreference::System {
                    ThemePreference::System.apply(studio.settings.palette, Some(window), cx);
                    cx.notify();
                }
            });
        });
        let bounds_sub = cx.observe_window_bounds(window, |studio, window, cx| {
            studio.settings.layout.window_bounds = Some(SavedWindowBounds::from_window_bounds(
                window.window_bounds(),
            ));
            studio.schedule_session_save(window, cx);
        });
        let weak_close = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = weak_close.update(cx, |studio, cx| {
                studio.settings.layout.window_bounds = Some(SavedWindowBounds::from_window_bounds(
                    window.window_bounds(),
                ));
                studio.persist_session(cx);
            });
            true
        });
        let quit_sub = cx.on_app_quit(|studio, cx| {
            studio.persist_session(cx);
            async {}
        });

        let show_diagnostics = settings.layout.show_diagnostics;
        let show_ai_chat = settings.layout.show_ai_chat;
        let left_sidebar_width = settings
            .layout
            .left_sidebar_width
            .unwrap_or(DEFAULT_LEFT_SIDEBAR_WIDTH)
            .clamp(170.0, 420.0);
        let ai_panel_width = settings
            .layout
            .ai_panel_width
            .unwrap_or(DEFAULT_AI_PANEL_WIDTH)
            .clamp(260.0, 560.0);
        let diagnostics_height = settings
            .layout
            .diagnostics_height
            .unwrap_or(DEFAULT_DIAGNOSTICS_HEIGHT)
            .clamp(110.0, 460.0);
        let mut no_project_ai_session = ProjectAiSession::new();
        no_project_ai_session.draft_input = settings.session.no_project_ai_draft.clone();

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        Self {
            focus_handle,
            model: WorkspaceModel::new(),
            settings,
            tree_state,
            tree_expanded_state: HashMap::new(),
            last_observed_tree_selection: None,
            suppress_tree_sync: false,
            project_tabs_scroll: ScrollHandle::new(),
            project_tabs_overflow: false,
            tree_locale_search,
            tree_locale_popover_project: None,
            tree_locale_selected_ix: 0,
            tree_locale_scroll: ScrollHandle::new(),
            node_meta: HashMap::new(),
            source_editor,
            output_editor,
            config_editor,
            project_summary,
            last_synced_source_text: None,
            force_gui_config_paths: HashSet::new(),
            show_diagnostics,
            show_ai_chat,
            left_sidebar_width,
            ai_panel_width,
            diagnostics_height,
            pending_output_restore: HashMap::new(),
            session_save_task: None,
            restoring_session: false,
            #[cfg(debug_assertions)]
            persist_disabled,
            chat_input,
            ai_keystore,
            ai_client,
            ai_providers,
            ai_models_loading: false,
            ai_has_models: false,
            model_select,
            selected_model,
            ai_sessions: HashMap::new(),
            no_project_ai_session,
            settings_active_tab: 0,
            settings_key_inputs: HashMap::new(),
            settings_provider_search: None,
            settings_provider_search_sub: None,
            settings_key_error: None,
            file_dialog_error: None,
            file_dialog_sub: None,
            tokio_rt,
            compile_tasks: HashMap::new(),
            model_load_task: None,
            watch_task: None,
            _watcher: None,
            last_self_save: None,
            _subscriptions: vec![
                sub,
                config_sub,
                summary_sub,
                tree_event_sub,
                tree_observe_sub,
                tree_locale_search_sub,
                chat_sub,
                model_sub,
                appearance_sub,
                bounds_sub,
                quit_sub,
            ],
        }
    }

    #[cfg(debug_assertions)]
    fn is_persist_disabled(&self) -> bool {
        self.persist_disabled
    }

    #[cfg(not(debug_assertions))]
    fn is_persist_disabled(&self) -> bool {
        false
    }

    /// Compiles all loaded configured projects synchronously (used by deterministic tests).
    #[cfg(debug_assertions)]
    pub fn compile_all_projects_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.model.projects.len();
        for proj_ix in 0..count {
            if let Some(proj) = self.model.projects.get(proj_ix)
                && proj.is_configured
            {
                let cfg_path = proj.config_path.clone();
                match self
                    .tokio_rt
                    .block_on(compile_and_write_async(cfg_path, true))
                {
                    Ok((cfg, report)) => {
                        self.model.apply_compile_result(proj_ix, cfg, report);
                    }
                    Err(err) => {
                        warn!(error = %err, "isolated project failed to compile");
                    }
                }
            }
        }
        if !self.model.projects.is_empty() {
            let active = self
                .model
                .active_project_ix
                .unwrap_or(0)
                .min(self.model.projects.len() - 1);
            self.model.select_project(active);
            self.activate_project_ui(active, window, cx);
        }
        self.refresh_tree(cx);
        cx.notify();
    }

    /// Loads a file into the editor pane (used by deterministic tests).
    #[cfg(debug_assertions)]
    pub fn open_editor_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.load_file_into_editor(path, window, cx);
        self.refresh_tree(cx);
        cx.notify();
    }

    /// Switches the active project to its Project Summary view (used by deterministic tests).
    #[cfg(debug_assertions)]
    pub fn open_active_project_summary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(proj) = self.model.active_project_mut() {
            proj.set_active_project_summary();
            self.sync_project_summary_view(true, window, cx);
            self.refresh_tree(cx);
            cx.notify();
        }
    }

    /// Opens the Settings dialog to the given tab index (used by deterministic tests).
    #[cfg(debug_assertions)]
    pub fn open_settings(&mut self, tab_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_dialog(tab_ix, window, cx);
        cx.notify();
    }

    /// Loads a deterministic AI model list and chat transcript into the active project's AI panel.
    #[cfg(debug_assertions)]
    pub fn load_ai_chat_state(
        &mut self,
        state: AiChatStateFixture,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let groups: Vec<SelectGroup<ModelOption>> = state
            .groups
            .into_iter()
            .map(|group| {
                let items: Vec<ModelOption> = group
                    .items
                    .into_iter()
                    .map(|item| ModelOption {
                        provider_label: SharedString::from(item.provider_label),
                        model: SharedString::from(item.model),
                        spec: SharedString::from(item.spec),
                        disabled: false,
                    })
                    .collect();
                SelectGroup::new(group.title).items(items)
            })
            .collect();

        let selected = SharedString::from(state.selected_model);
        self.model_select.update(cx, |select, cx| {
            select.set_items(ModelSelectDelegate::new(groups), window, cx);
            select.set_selected_value(&selected, window, cx);
        });
        self.selected_model = Some(selected.to_string());
        self.ai_has_models = true;
        self.ai_models_loading = false;

        let entries: Vec<ChatEntry> = state
            .entries
            .into_iter()
            .map(|entry| match entry {
                AiChatEntryFixture::User { content } => ChatEntry::User { content },
                AiChatEntryFixture::ToolCall {
                    call_id,
                    name,
                    summary,
                    status,
                    detail,
                } => ChatEntry::ToolCall {
                    call_id,
                    name,
                    summary,
                    status: match status.as_str() {
                        "preparing" => ToolCallStatus::Preparing,
                        "running" => ToolCallStatus::Running,
                        "error" => ToolCallStatus::Error,
                        _ => ToolCallStatus::Done,
                    },
                    detail,
                },
                AiChatEntryFixture::Assistant {
                    provider_label,
                    content,
                } => ChatEntry::Assistant {
                    provider_label: SharedString::from(provider_label),
                    content,
                    streaming: false,
                    stopped: false,
                },
                AiChatEntryFixture::Notice { is_error, content } => {
                    ChatEntry::Notice { is_error, content }
                }
            })
            .collect();

        if let Some(key) = self.active_project_key()
            && let Some(session) = self.ai_sessions.get_mut(&key)
        {
            session.entries = entries;
        }
        cx.notify();
    }

    fn restore_saved_session(
        &mut self,
        initial_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restoring_session = true;
        let saved_session = self.settings.session.clone();
        let mut projects_to_compile = Vec::new();

        for saved_ws_root in saved_session.open_workspaces {
            if !saved_ws_root.join("polyglot.toml").exists() {
                continue;
            }
            match self.model.open_path(&saved_ws_root) {
                Ok(OpenPathResult::Workspace {
                    project_indices, ..
                }) => {
                    for proj_ix in project_indices {
                        if let Some(proj) = self.model.projects.get(proj_ix) {
                            let key = canonical_config_key(&proj.config_path);
                            self.ai_sessions
                                .entry(key)
                                .or_insert_with(ProjectAiSession::new);
                        }
                    }
                }
                Ok(OpenPathResult::Project(_)) => {}
                Err(err) => {
                    warn!(
                        error = %err,
                        path = %saved_ws_root.display(),
                        "skipping saved session workspace that failed to load"
                    );
                }
            }
        }

        for saved_proj in saved_session.open_projects {
            if !saved_proj.root_dir.join("polyglot.toml").exists() {
                continue;
            }
            match self.model.open_project(&saved_proj.root_dir) {
                Ok(proj_ix) => {
                    if let Some(proj) = self.model.projects.get_mut(proj_ix) {
                        let key = canonical_config_key(&proj.config_path);
                        let mut ai_sess = ProjectAiSession::new();
                        ai_sess.draft_input = saved_proj.ai_draft_prompt;
                        self.ai_sessions.insert(key.clone(), ai_sess);

                        match saved_proj.active_doc {
                            Some(SavedActiveDocument::ProjectSummary) if proj.is_configured => {
                                proj.set_active_project_summary();
                            }
                            Some(SavedActiveDocument::Source { path }) if path.is_file() => {
                                let locale = proj.locale_for_file(&path);
                                proj.set_active_source(path, locale);
                            }
                            Some(SavedActiveDocument::Output {
                                target_id,
                                relative_path,
                            }) => {
                                self.pending_output_restore
                                    .insert(key, (target_id, relative_path));
                                if proj.is_configured {
                                    projects_to_compile.push(proj_ix);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Err(err) => {
                    warn!(
                        error = %err,
                        path = %saved_proj.root_dir.display(),
                        "skipping saved session project that failed to load"
                    );
                }
            }
        }

        // Restore previously active project tab before applying any explicit CLI paths.
        if let Some(active_root) = saved_session.active_project {
            let target = canonical_config_key(&active_root);
            if let Some(ix) = self.model.projects.iter().position(|p| {
                canonical_config_key(&p.root_dir) == target || p.root_dir == active_root
            }) {
                self.model.select_project(ix);
            }
        }

        // Open any explicit startup paths (projects or workspaces) on top of the restored session.
        for path in initial_paths {
            match self.model.open_path(&path) {
                Ok(OpenPathResult::Project(proj_ix)) => {
                    if let Some(proj) = self.model.projects.get(proj_ix) {
                        let key = canonical_config_key(&proj.config_path);
                        let root_dir = proj.root_dir.clone();
                        self.ai_sessions
                            .entry(key)
                            .or_insert_with(ProjectAiSession::new);
                        self.settings.record_recent_project(&root_dir);
                    }
                }
                Ok(OpenPathResult::Workspace {
                    workspace_ix,
                    project_indices,
                }) => {
                    if let Some(ws) = self.model.workspaces.get(workspace_ix) {
                        let ws_root = ws.root_dir.clone();
                        self.settings.record_recent_project(&ws_root);
                    }
                    for proj_ix in project_indices {
                        if let Some(proj) = self.model.projects.get(proj_ix) {
                            let key = canonical_config_key(&proj.config_path);
                            self.ai_sessions
                                .entry(key)
                                .or_insert_with(ProjectAiSession::new);
                            if proj.is_configured && !projects_to_compile.contains(&proj_ix) {
                                projects_to_compile.push(proj_ix);
                            }
                        }
                    }
                }
                Err(err) => {
                    warn!(error = %err, path = %path.display(), "failed to open startup path");
                }
            }
        }

        if let Some(active_ix) = self.model.active_project_ix {
            self.activate_project_ui(active_ix, window, cx);
            if self
                .model
                .projects
                .get(active_ix)
                .is_some_and(|p| p.is_configured)
                && !projects_to_compile.contains(&active_ix)
            {
                projects_to_compile.push(active_ix);
            }
        } else {
            self.refresh_tree(cx);
        }

        self.restore_active_chat_draft(window, cx);
        for proj_ix in projects_to_compile {
            self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
        }

        self.restoring_session = false;
        self.sync_app_menus(cx);
        self.persist_session(cx);
    }

    fn persist_session(&mut self, cx: &mut Context<Self>) {
        if self.restoring_session || self.is_persist_disabled() {
            return;
        }
        self.save_active_chat_draft(cx);

        self.settings.layout.show_diagnostics = self.show_diagnostics;
        self.settings.layout.show_ai_chat = self.show_ai_chat;
        self.settings.layout.left_sidebar_width = Some(self.left_sidebar_width);
        self.settings.layout.ai_panel_width = Some(self.ai_panel_width);
        self.settings.layout.diagnostics_height = Some(self.diagnostics_height);

        let mut open_projects = Vec::with_capacity(self.model.projects.len());
        for proj in &self.model.projects {
            let key = canonical_config_key(&proj.config_path);
            let active_doc = match &proj.active_doc {
                Some(ActiveDocument::ProjectSummary) => Some(SavedActiveDocument::ProjectSummary),
                Some(ActiveDocument::Source { path, .. }) => {
                    Some(SavedActiveDocument::Source { path: path.clone() })
                }
                Some(ActiveDocument::Output { target_ix, file_ix }) => proj
                    .report
                    .as_ref()
                    .and_then(|r| r.targets.get(*target_ix))
                    .and_then(|t| {
                        t.files.get(*file_ix).map(|f| SavedActiveDocument::Output {
                            target_id: t.target_id.clone(),
                            relative_path: f.relative_path.clone(),
                        })
                    })
                    .or_else(|| {
                        self.pending_output_restore
                            .get(&key)
                            .map(|(target_id, relative_path)| SavedActiveDocument::Output {
                                target_id: target_id.clone(),
                                relative_path: relative_path.clone(),
                            })
                    }),
                None => None,
            };
            let ai_draft_prompt = self
                .ai_sessions
                .get(&key)
                .map(|s| s.draft_input.clone())
                .unwrap_or_default();

            open_projects.push(SavedProjectSession {
                root_dir: proj.root_dir.clone(),
                active_doc,
                ai_draft_prompt,
            });
        }

        self.settings.session.open_workspaces = self
            .model
            .workspaces
            .iter()
            .map(|w| w.root_dir.clone())
            .collect();
        self.settings.session.open_projects = open_projects;
        self.settings.session.active_project =
            self.model.active_project().map(|p| p.root_dir.clone());
        self.settings.session.no_project_ai_draft = self.no_project_ai_session.draft_input.clone();

        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to persist GUI session");
        }
    }

    fn schedule_session_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.restoring_session || self.is_persist_disabled() {
            return;
        }
        self.session_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SESSION_SAVE_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |studio, cx| {
                studio.persist_session(cx);
            });
        }));
    }

    fn active_project_key(&self) -> Option<PathBuf> {
        self.model
            .active_project()
            .map(|p| canonical_config_key(&p.config_path))
    }

    fn project_index_by_key(&self, key: &Path) -> Option<usize> {
        self.model
            .projects
            .iter()
            .position(|p| canonical_config_key(&p.config_path) == key)
    }

    fn ai_session_for(&self, key: Option<&Path>) -> Option<&ProjectAiSession> {
        match key {
            Some(k) => self.ai_sessions.get(k),
            None => Some(&self.no_project_ai_session),
        }
    }

    fn active_ai_session(&self) -> &ProjectAiSession {
        if let Some(key) = self.active_project_key()
            && let Some(session) = self.ai_sessions.get(&key)
        {
            return session;
        }
        &self.no_project_ai_session
    }

    fn ai_session_mut(&mut self, key: Option<&Path>) -> &mut ProjectAiSession {
        match key {
            Some(k) => self
                .ai_sessions
                .entry(k.to_path_buf())
                .or_insert_with(ProjectAiSession::new),
            None => &mut self.no_project_ai_session,
        }
    }

    fn is_project_ai_running(&self, config_path: &Path) -> bool {
        let key = canonical_config_key(config_path);
        self.ai_sessions.get(&key).is_some_and(|s| s.streaming)
    }

    fn is_active_project_ai_locked(&self) -> bool {
        self.active_project_key()
            .is_some_and(|key| self.ai_sessions.get(&key).is_some_and(|s| s.streaming))
    }

    fn is_project_watch_muted(&self, config_path: &Path) -> bool {
        let key = canonical_config_key(config_path);
        self.ai_sessions
            .get(&key)
            .is_some_and(ProjectAiSession::is_watch_muted)
    }

    fn save_active_chat_draft(&mut self, cx: &mut Context<Self>) {
        let draft = self.chat_input.read(cx).value().to_string();
        let key = self.active_project_key();
        self.ai_session_mut(key.as_deref()).draft_input = draft;
    }

    fn restore_active_chat_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.active_ai_session().draft_input.clone();
        self.chat_input.update(cx, |input, cx| {
            input.set_value(draft, window, cx);
        });
    }

    fn open_project_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.save_active_chat_draft(cx);
        let opened = self.model.open_path(path)?;
        let (focus_ix, compile_indices) = match opened {
            OpenPathResult::Project(proj_ix) => {
                if let Some(proj) = self.model.projects.get(proj_ix) {
                    let key = canonical_config_key(&proj.config_path);
                    let root_dir = proj.root_dir.clone();
                    self.ai_sessions
                        .entry(key)
                        .or_insert_with(ProjectAiSession::new);
                    self.settings.record_recent_project(&root_dir);
                }
                (Some(proj_ix), vec![proj_ix])
            }
            OpenPathResult::Workspace {
                workspace_ix,
                project_indices,
            } => {
                if let Some(ws) = self.model.workspaces.get(workspace_ix) {
                    let ws_root = ws.root_dir.clone();
                    self.settings.record_recent_project(&ws_root);
                }
                for &proj_ix in &project_indices {
                    if let Some(proj) = self.model.projects.get(proj_ix) {
                        let key = canonical_config_key(&proj.config_path);
                        self.ai_sessions
                            .entry(key)
                            .or_insert_with(ProjectAiSession::new);
                    }
                }
                (project_indices.first().copied(), project_indices)
            }
        };

        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to persist recent projects");
        }
        self.sync_app_menus(cx);

        if let Some(proj_ix) = focus_ix {
            self.activate_project_ui(proj_ix, window, cx);
        } else {
            self.refresh_tree(cx);
        }
        self.restore_active_chat_draft(window, cx);
        self.persist_session(cx);
        for proj_ix in compile_indices {
            if self
                .model
                .projects
                .get(proj_ix)
                .is_some_and(|p| p.is_configured)
            {
                self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
            }
        }
        Ok(())
    }

    fn on_open_recent_project(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(err) = self.open_project_path(path, window, cx) {
            warn!(error = %err, dir = %path.display(), "failed to open recent project");
            self.settings.remove_recent_project(path);
            let _ = self.settings.save();
            self.sync_app_menus(cx);
            let detail = if !path.join("polyglot.toml").exists() {
                tf(
                    keys::DIALOG_OPEN_ERROR_MISSING_CONFIG,
                    &[("dir", path.display().to_string().into())],
                )
            } else {
                err.to_string()
            };
            window.open_dialog(cx, move |dialog, _, cx| {
                dialog
                    .title(t(keys::DIALOG_OPEN_ERROR_TITLE))
                    .w(px(460.))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().foreground)
                            .child(detail.clone()),
                    )
            });
        }
        cx.notify();
    }

    fn on_clear_recent_projects(&mut self, cx: &mut Context<Self>) {
        self.settings.clear_recent_projects();
        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to save cleared recent projects");
        }
        self.sync_app_menus(cx);
        cx.notify();
    }

    fn sync_app_menus(&self, cx: &mut Context<Self>) {
        set_app_menus(
            self.show_diagnostics,
            self.show_ai_chat,
            &self.settings.recent_projects,
            cx,
        );
    }

    fn switch_project_tab(&mut self, proj_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.active_project_ix == Some(proj_ix) {
            return;
        }
        self.save_active_chat_draft(cx);
        if self.model.select_project(proj_ix).is_some() {
            self.activate_project_ui_with_tree(proj_ix, false, window, cx);
            self.restore_active_chat_draft(window, cx);
            self.persist_session(cx);
            if self.model.active_project().is_some_and(|p| {
                p.is_configured && p.report.is_none() && !self.is_project_ai_running(&p.config_path)
            }) {
                self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
            }
        }
    }

    fn close_project_tab(&mut self, proj_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.save_active_chat_draft(cx);
        if let Some(proj) = self.model.projects.get(proj_ix) {
            let key = canonical_config_key(&proj.config_path);
            // Dropping the closed project's session cancels only its in-flight AI stream & compile task.
            self.ai_sessions.remove(&key);
            self.compile_tasks.remove(&key);
            self.force_gui_config_paths.remove(&key);
            self.pending_output_restore.remove(&key);
            self.clear_project_tree_expanded_state(&key);
        }
        let next_active = self.model.close_project(proj_ix);
        if let Some(active_ix) = next_active {
            self.activate_project_ui(active_ix, window, cx);
        } else {
            self.last_synced_source_text = None;
            self.refresh_tree(cx);
            self.source_editor.update(cx, |editor, cx| {
                editor.set_value(t(keys::EDITOR_PLACEHOLDER_OPEN), window, cx);
                editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            });
            self.output_editor.update(cx, |editor, cx| {
                editor.set_value(t(keys::EDITOR_PLACEHOLDER_OUTPUT), window, cx);
                editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            });
            self._watcher = None;
            self.watch_task = None;
        }
        self.restore_active_chat_draft(window, cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn close_workspace(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_active_chat_draft(cx);
        if let Some(ws) = self.model.workspaces.get(workspace_ix) {
            let ws_key = format!("ws:{}", canonical_config_key(&ws.root_dir).display());
            self.tree_expanded_state.remove(&ws_key);
        }
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);
        for proj_ix in member_indices {
            if let Some(proj) = self.model.projects.get(proj_ix) {
                let key = canonical_config_key(&proj.config_path);
                self.ai_sessions.remove(&key);
                self.compile_tasks.remove(&key);
                self.force_gui_config_paths.remove(&key);
                self.pending_output_restore.remove(&key);
                self.clear_project_tree_expanded_state(&key);
            }
        }
        let next_active = self.model.close_workspace(workspace_ix);
        if let Some(active_ix) = next_active {
            self.activate_project_ui(active_ix, window, cx);
        } else {
            self.last_synced_source_text = None;
            self.refresh_tree(cx);
            self.source_editor.update(cx, |editor, cx| {
                editor.set_value(t(keys::EDITOR_PLACEHOLDER_OPEN), window, cx);
                editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            });
            self.output_editor.update(cx, |editor, cx| {
                editor.set_value(t(keys::EDITOR_PLACEHOLDER_OUTPUT), window, cx);
                editor.set_highlighter(PolyglotLanguage::PlainText.as_str(), cx);
            });
            self._watcher = None;
            self.watch_task = None;
        }
        self.restore_active_chat_draft(window, cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn activate_project_ui(&mut self, proj_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_project_ui_with_tree(proj_ix, true, window, cx);
    }

    fn activate_project_ui_with_tree(
        &mut self,
        proj_ix: usize,
        rebuild_tree: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_doc = self
            .model
            .projects
            .get(proj_ix)
            .and_then(|p| p.active_doc.clone());
        match active_doc {
            Some(ActiveDocument::ProjectSummary) => {
                self.sync_project_summary_view(true, window, cx);
            }
            Some(ActiveDocument::Source { path, .. }) => {
                self.load_file_into_editor(&path, window, cx);
            }
            Some(ActiveDocument::Output { target_ix, file_ix }) => {
                self.load_output_into_editor(target_ix, file_ix, window, cx);
            }
            None => {}
        }
        self.sync_project_summary_view(false, window, cx);
        self.sync_config_editor_readonly(cx);
        self.project_tabs_scroll.scroll_to_item(proj_ix);
        if rebuild_tree {
            self.refresh_tree(cx);
        } else {
            self.sync_tree_selection_to_active_doc(cx);
        }
        self.rebuild_watchers(window, cx);
        cx.notify();
    }

    fn sync_project_summary_view(
        &mut self,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.active_project() else {
            return;
        };
        let name = proj.config.project.name.clone();
        let root_dir = proj.root_dir.clone();
        let source_format = proj.config.project.source_format;
        let source_locale = proj.config.project.source_locale.clone();
        let target_count = proj.config.targets.len();
        let compile_status = proj.status;
        let summary = self.model.active_status_summary().cloned();
        self.project_summary.update(cx, |view, cx| {
            view.sync_project(
                name,
                root_dir,
                source_format,
                source_locale,
                target_count,
                compile_status,
                summary,
                reset_filters,
                window,
                cx,
            );
        });
    }

    fn on_project_summary_event(
        &mut self,
        _view: &Entity<ProjectSummaryView>,
        event: &ProjectSummaryEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProjectSummaryEvent::JumpToSpan { span } => {
                self.jump_to_span(span, window, cx);
            }
            ProjectSummaryEvent::OpenConfig => {
                if let Some(cfg_path) = self.model.active_project().map(|p| p.config_path.clone()) {
                    self.load_file_into_editor(&cfg_path, window, cx);
                    self.sync_tree_selection_to_active_doc(cx);
                    self.persist_session(cx);
                }
            }
        }
    }

    fn jump_to_span(&mut self, span: &SpanInfo, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = span.file.as_ref() else {
            return;
        };
        let path = if file.is_absolute() {
            file.clone()
        } else if let Some(proj) = self.model.active_project() {
            proj.root_dir.join(file)
        } else {
            file.clone()
        };
        if !path.is_file() {
            return;
        }
        self.load_file_into_editor(&path, window, cx);
        if let Some(line) = span.line {
            let row = line.saturating_sub(1) as u32;
            let col = span.column.unwrap_or(1).saturating_sub(1) as u32;
            self.source_editor.update(cx, |editor, cx| {
                editor.set_cursor_position(EditorPosition::new(row, col), window, cx);
            });
        }
        self.sync_tree_selection_to_active_doc(cx);
        self.persist_session(cx);
    }

    fn stable_tree_node_key(&self, node_id: &str) -> Option<String> {
        let kind = self.node_meta.get(node_id)?;
        match kind {
            TreeNodeKind::WorkspaceRoot { workspace_ix } => self
                .model
                .workspaces
                .get(*workspace_ix)
                .map(|ws| format!("ws:{}", canonical_config_key(&ws.root_dir).display())),
            TreeNodeKind::ProjectRoot { project_ix } => self
                .model
                .projects
                .get(*project_ix)
                .map(|p| format!("proj:{}", canonical_config_key(&p.config_path).display())),
            TreeNodeKind::LocaleFolder { project_ix, locale } => {
                self.model.projects.get(*project_ix).map(|p| {
                    format!(
                        "loc:{}:{locale}",
                        canonical_config_key(&p.config_path).display()
                    )
                })
            }
            TreeNodeKind::OutputRoot { project_ix } => {
                self.model.projects.get(*project_ix).map(|p| {
                    format!(
                        "out-root:{}",
                        canonical_config_key(&p.config_path).display()
                    )
                })
            }
            TreeNodeKind::OutputGroup {
                project_ix, group, ..
            } => self.model.projects.get(*project_ix).map(|p| {
                format!(
                    "out-group:{}:{group}",
                    canonical_config_key(&p.config_path).display()
                )
            }),
            TreeNodeKind::ConfigFile { .. }
            | TreeNodeKind::SourceFile { .. }
            | TreeNodeKind::OutputFile { .. } => None,
        }
    }

    fn clear_project_tree_expanded_state(&mut self, canonical_config: &Path) {
        let needle = canonical_config.display().to_string();
        let proj_key = format!("proj:{needle}");
        let loc_prefix = format!("loc:{needle}:");
        let out_root_key = format!("out-root:{needle}");
        let out_group_prefix = format!("out-group:{needle}:");
        self.tree_expanded_state.retain(|k, _| {
            k != &proj_key
                && !k.starts_with(&loc_prefix)
                && k != &out_root_key
                && !k.starts_with(&out_group_prefix)
        });
    }

    fn capture_tree_expanded_state(&mut self, cx: &App) {
        let entries: Vec<(String, bool)> = {
            let tree = self.tree_state.read(cx);
            let mut out = Vec::new();
            let mut ix = 0;
            while let Some(entry) = tree.entry(ix) {
                if entry.is_folder() {
                    out.push((entry.item().id.to_string(), entry.is_expanded()));
                }
                ix += 1;
            }
            out
        };
        for (node_id, expanded) in entries {
            if let Some(key) = self.stable_tree_node_key(&node_id) {
                self.tree_expanded_state.insert(key, expanded);
            }
        }
    }

    fn apply_tree_expanded_state(&mut self, nodes: &mut [TreeDescriptor]) {
        for node in nodes {
            if let Some(key) = self.stable_tree_node_key(&node.id) {
                if let Some(&saved) = self.tree_expanded_state.get(&key) {
                    node.expanded = saved;
                } else {
                    self.tree_expanded_state.insert(key, node.expanded);
                }
            }
            if !node.children.is_empty() {
                self.apply_tree_expanded_state(&mut node.children);
            }
        }
    }

    fn is_tree_node_expanded(&self, node_id: &str, cx: &App) -> bool {
        let tree = self.tree_state.read(cx);
        let id = SharedString::from(node_id.to_string());
        tree.index_of(&id)
            .and_then(|ix| tree.entry(ix))
            .is_some_and(|entry| entry.is_expanded())
    }

    fn select_tree_node_without_rebuild(&mut self, node_id: &str, cx: &mut Context<Self>) {
        self.suppress_tree_sync = true;
        self.last_observed_tree_selection = Some(node_id.to_string());
        self.tree_state.update(cx, |tree, cx| {
            let target = TreeItem::new(node_id.to_string(), "");
            tree.set_selected_item(Some(&target), cx);
        });
        self.suppress_tree_sync = false;
        cx.notify();
    }

    fn sync_tree_selection_to_active_doc(&mut self, cx: &mut Context<Self>) {
        let Some(selected_id) = self.find_tree_id_for_active_doc() else {
            return;
        };
        self.select_tree_node_without_rebuild(&selected_id, cx);
    }

    fn on_tree_event(
        &mut self,
        _tree: &Entity<TreeState>,
        event: &TreeEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let (id, expanded) = match event {
            TreeEvent::Expanded(id) => (id.as_ref(), true),
            TreeEvent::Collapsed(id) => (id.as_ref(), false),
        };
        if let Some(key) = self.stable_tree_node_key(id) {
            self.tree_expanded_state.insert(key, expanded);
        }
    }

    fn on_tree_state_changed(
        &mut self,
        tree: Entity<TreeState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_tree_sync {
            return;
        }
        let selected_id = tree
            .read(cx)
            .selected_item()
            .map(|item| item.id.to_string());
        if selected_id == self.last_observed_tree_selection {
            return;
        }
        self.last_observed_tree_selection = selected_id.clone();
        if let Some(id) = selected_id {
            self.sync_focus_from_tree_selection(&id, window, cx);
        }
    }

    fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        self.capture_tree_expanded_state(cx);
        let mut descriptors = self.model.build_tree_descriptors();
        self.node_meta = self.model.node_lookup.clone();
        self.apply_tree_expanded_state(&mut descriptors);
        let items: Vec<TreeItem> = descriptors.iter().map(descriptor_to_tree_item).collect();
        let selected_id = self.find_tree_id_for_active_doc();

        self.suppress_tree_sync = true;
        self.last_observed_tree_selection = selected_id.clone();
        self.tree_state.update(cx, |tree, cx| {
            tree.set_items(items, cx);
            if let Some(id) = selected_id {
                let target = TreeItem::new(id, "");
                tree.set_selected_item(Some(&target), cx);
            }
        });
        self.suppress_tree_sync = false;
        cx.notify();
    }

    fn find_tree_id_for_active_doc(&self) -> Option<String> {
        let active_proj_ix = self.model.active_project_ix?;
        match self.model.active_doc()? {
            ActiveDocument::ProjectSummary => self.node_meta.iter().find_map(|(id, kind)| {
                matches!(kind, TreeNodeKind::ProjectRoot { project_ix } if *project_ix == active_proj_ix)
                    .then(|| id.clone())
            }),
            ActiveDocument::Source {
                path: active_file, ..
            } => self.node_meta.iter().find_map(|(id, kind)| match kind {
                TreeNodeKind::SourceFile {
                    project_ix, path, ..
                }
                | TreeNodeKind::ConfigFile { project_ix, path }
                    if *project_ix == active_proj_ix && path == active_file =>
                {
                    Some(id.clone())
                }
                _ => None,
            }),
            ActiveDocument::Output {
                target_ix: active_target_ix,
                file_ix: active_file_ix,
            } => self.node_meta.iter().find_map(|(id, kind)| match kind {
                TreeNodeKind::OutputFile {
                    project_ix,
                    target_ix,
                    file_ix,
                } if *project_ix == active_proj_ix
                    && target_ix == active_target_ix
                    && file_ix == active_file_ix =>
                {
                    Some(id.clone())
                }
                _ => None,
            }),
        }
    }

    fn load_file_into_editor(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let content = std::fs::read_to_string(path).unwrap_or_else(|err| {
            tf(
                keys::EDITOR_READ_ERROR,
                &[
                    ("path", path.display().to_string().into()),
                    ("error", err.to_string().into()),
                ],
            )
        });
        if let Some(proj) = self.model.active_project_mut() {
            let locale = proj.locale_for_file(path);
            proj.set_active_source(path.to_path_buf(), locale);
        }
        let lang = PolyglotLanguage::from_source_path(path);
        self.last_synced_source_text = Some((path.to_path_buf(), content.clone()));
        self.source_editor.update(cx, |editor, cx| {
            editor.set_highlighter(lang.as_str(), cx);
            editor.set_value(content, window, cx);
        });
        if path.file_name().is_some_and(|n| n == "polyglot.toml") {
            self.config_editor.update(cx, |cfg, cx| {
                cfg.load_from_path(path, window, cx);
            });
            self.sync_config_editor_readonly(cx);
        }
        cx.notify();
    }

    fn is_active_config_file(&self) -> bool {
        !self.model.is_viewing_output()
            && self
                .model
                .active_file()
                .is_some_and(|p| p.file_name().is_some_and(|n| n == "polyglot.toml"))
    }

    fn effective_config_editor_mode(&self) -> ConfigEditorMode {
        if let Some(path) = self.model.active_file()
            && path.file_name().is_some_and(|n| n == "polyglot.toml")
            && self
                .force_gui_config_paths
                .contains(&canonical_config_key(path))
        {
            return ConfigEditorMode::Gui;
        }
        self.settings.config_editor_mode
    }

    fn sync_config_editor_readonly(&self, cx: &mut Context<Self>) {
        let locked = self.is_active_project_ai_locked();
        self.config_editor.update(cx, |cfg, cx| {
            cfg.set_readonly(locked, cx);
        });
    }

    fn set_config_editor_mode(
        &mut self,
        mode: ConfigEditorMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.model.active_file().cloned()
            && path.file_name().is_some_and(|n| n == "polyglot.toml")
        {
            self.force_gui_config_paths
                .remove(&canonical_config_key(&path));
            self.settings.config_editor_mode = mode;
            if let Err(err) = self.settings.save() {
                warn!(error = %err, "failed to save config editor mode preference");
            }
            match mode {
                ConfigEditorMode::Gui => {
                    self.config_editor.update(cx, |cfg, cx| {
                        cfg.load_from_path(&path, window, cx);
                    });
                }
                ConfigEditorMode::Toml => {
                    let content = std::fs::read_to_string(&path).unwrap_or_default();
                    self.last_synced_source_text = Some((path.clone(), content.clone()));
                    self.source_editor.update(cx, |editor, cx| {
                        editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                        editor.set_value(content, window, cx);
                    });
                }
            }
            self.sync_config_editor_readonly(cx);
            cx.notify();
        }
    }

    fn on_config_editor_event(
        &mut self,
        _state: &Entity<ConfigEditorView>,
        event: &ConfigEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ConfigEditorEvent::SwitchToToml => {
                self.set_config_editor_mode(ConfigEditorMode::Toml, window, cx);
            }
            ConfigEditorEvent::Changed { config_path, draft } => {
                if self.is_project_ai_running(config_path) {
                    return;
                }
                let Some(project_ix) =
                    self.project_index_by_key(&canonical_config_key(config_path))
                else {
                    return;
                };
                let (project_root, prev_locales): (PathBuf, HashSet<String>) = self
                    .model
                    .projects
                    .get(project_ix)
                    .map(|p| {
                        let mut set: HashSet<String> = p
                            .draft
                            .project
                            .locales
                            .iter()
                            .map(|l| l.to_ascii_lowercase())
                            .collect();
                        if let Some(src) = &p.draft.project.source_locale {
                            set.insert(src.to_ascii_lowercase());
                        }
                        (p.root_dir.clone(), set)
                    })
                    .unwrap_or_default();
                let toml_text = match draft.to_toml_string() {
                    Ok(text) => text,
                    Err(err) => {
                        error!(error = %err, file = %config_path.display(), "failed to serialize polyglot.toml");
                        if let Some(proj) = self.model.projects.get_mut(project_ix) {
                            proj.last_compile_error = Some(err.to_string());
                            proj.status = CompileStatus::Errors(1);
                        }
                        cx.notify();
                        return;
                    }
                };
                self.last_self_save = Some((config_path.clone(), Instant::now()));
                if let Err(err) = self.model.save_file(config_path, &toml_text) {
                    error!(error = %err, file = %config_path.display(), "failed to save polyglot.toml");
                    if let Some(proj) = self.model.projects.get_mut(project_ix) {
                        proj.last_compile_error = Some(err.to_string());
                        proj.status = CompileStatus::Errors(1);
                    }
                    cx.notify();
                    return;
                }

                // Keep the raw TOML source editor synchronized quietly without triggering re-save.
                if self.model.active_file().is_some_and(|p| p == config_path) {
                    self.last_synced_source_text = Some((config_path.clone(), toml_text.clone()));
                    self.source_editor.update(cx, |editor, cx| {
                        editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                        editor.set_value(toml_text, window, cx);
                    });
                }

                // Seed newly added target locales with source-locale files & messages so they
                // immediately show as untranslated in the project summary.
                if let Ok(validated_cfg) = draft.try_into_config() {
                    for loc in &validated_cfg.project.locales {
                        if !prev_locales.contains(&loc.to_ascii_lowercase())
                            && !loc.eq_ignore_ascii_case(&validated_cfg.project.source_locale)
                            && let Err(err) =
                                seed_target_locale_from_source(&project_root, &validated_cfg, loc)
                        {
                            warn!(
                                error = %err,
                                locale = %loc,
                                "failed to seed target locale files from source"
                            );
                        }
                    }
                }

                let _ = self.model.reload_project(project_ix);
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);

                let is_configured = self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.is_configured);
                if is_configured {
                    if let Some(proj) = self.model.projects.get_mut(project_ix) {
                        proj.status = CompileStatus::Dirty;
                    }
                    cx.notify();
                    self.schedule_compile(
                        project_ix,
                        Duration::from_millis(COMPILE_DEBOUNCE_MS),
                        window,
                        cx,
                    );
                } else {
                    cx.notify();
                }
            }
        }
    }

    fn filtered_available_locales(
        &self,
        project_ix: usize,
        query: &str,
    ) -> Vec<&'static SupportedLocale> {
        let query_lower = query.trim().to_ascii_lowercase();
        let used: HashSet<String> = self
            .model
            .projects
            .get(project_ix)
            .map(|p| {
                let mut set: HashSet<String> = p
                    .draft
                    .project
                    .locales
                    .iter()
                    .map(|l| l.to_ascii_lowercase())
                    .collect();
                if let Some(src) = &p.draft.project.source_locale {
                    set.insert(src.to_ascii_lowercase());
                }
                set
            })
            .unwrap_or_default();

        SUPPORTED_LOCALES
            .iter()
            .filter(|loc| !used.contains(&loc.tag.to_ascii_lowercase()))
            .filter(|loc| {
                query_lower.is_empty()
                    || loc.tag.to_ascii_lowercase().contains(&query_lower)
                    || loc.english_name.to_ascii_lowercase().contains(&query_lower)
                    || loc.native_name.to_ascii_lowercase().contains(&query_lower)
            })
            .collect()
    }

    fn tree_locale_move_selection(
        &mut self,
        project_ix: usize,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let query = self.tree_locale_search.read(cx).value().to_string();
        let len = self.filtered_available_locales(project_ix, &query).len();
        if len == 0 {
            return;
        }
        let cur = self.tree_locale_selected_ix.min(len - 1);
        let next = if delta >= 0 {
            (cur + delta as usize) % len
        } else {
            let back = delta.unsigned_abs() % len;
            (cur + len - back) % len
        };
        self.tree_locale_selected_ix = next;
        self.tree_locale_scroll.scroll_to_item(next);
        cx.notify();
    }

    fn tree_locale_confirm_selection(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let query = self.tree_locale_search.read(cx).value().to_string();
        let list = self.filtered_available_locales(project_ix, &query);
        if list.is_empty() {
            return false;
        }
        let idx = self.tree_locale_selected_ix.min(list.len() - 1);
        let tag = list[idx].tag.to_string();
        self.add_target_locale(project_ix, tag, window, cx);
        true
    }

    fn add_target_locale(
        &mut self,
        project_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((project_root, config_path, mut draft)) = self
            .model
            .projects
            .get(project_ix)
            .map(|p| (p.root_dir.clone(), p.config_path.clone(), p.draft.clone()))
        else {
            return;
        };

        if self.is_project_ai_running(&config_path) {
            return;
        }
        let already_exists = draft
            .project
            .locales
            .iter()
            .any(|l| l.eq_ignore_ascii_case(&locale))
            || draft
                .project
                .source_locale
                .as_deref()
                .is_some_and(|src| src.eq_ignore_ascii_case(&locale));
        if already_exists {
            return;
        }

        draft.project.locales.push(locale.clone());

        let toml_text = match draft.to_toml_string() {
            Ok(text) => text,
            Err(err) => {
                error!(error = %err, file = %config_path.display(), "failed to serialize polyglot.toml");
                if let Some(proj) = self.model.projects.get_mut(project_ix) {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
                cx.notify();
                return;
            }
        };

        self.last_self_save = Some((config_path.clone(), Instant::now()));
        if let Err(err) = self.model.save_file(&config_path, &toml_text) {
            error!(error = %err, file = %config_path.display(), "failed to save polyglot.toml");
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return;
        }

        if let Ok(validated_cfg) = draft.try_into_config()
            && let Err(err) = seed_target_locale_from_source(&project_root, &validated_cfg, &locale)
        {
            warn!(
                error = %err,
                locale = %locale,
                "failed to seed target locale files from source"
            );
        }

        if self.model.active_file().is_some_and(|p| p == &config_path) {
            self.last_synced_source_text = Some((config_path.clone(), toml_text.clone()));
            self.source_editor.update(cx, |editor, cx| {
                editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                editor.set_value(toml_text, window, cx);
            });
            self.config_editor.update(cx, |cfg, cx| {
                cfg.load_from_path(&config_path, window, cx);
            });
            self.sync_config_editor_readonly(cx);
        }

        let _ = self.model.reload_project(project_ix);
        self.refresh_tree(cx);
        self.rebuild_watchers(window, cx);

        if self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured)
        {
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.status = CompileStatus::Dirty;
            }
            if self.model.active_project_ix == Some(project_ix) {
                self.sync_project_summary_view(false, window, cx);
            }
            cx.notify();
            self.schedule_compile(project_ix, Duration::ZERO, window, cx);
        } else {
            cx.notify();
        }
    }

    fn add_output_target(
        &mut self,
        project_ix: usize,
        format: TargetFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((config_path, mut draft)) = self
            .model
            .projects
            .get(project_ix)
            .map(|p| (p.config_path.clone(), p.draft.clone()))
        else {
            return;
        };

        if self.is_project_ai_running(&config_path) {
            return;
        }
        if draft.targets.iter().any(|t| t.format == format) {
            return;
        }

        let existing_ids: HashSet<String> = draft.targets.iter().map(|t| t.id.clone()).collect();
        let id = unique_target_id(format.default_id(), &existing_ids);
        draft.targets.push(TargetConfig {
            id,
            format,
            output: format.default_output(),
            plural_style: AndroidPluralStyle::default(),
            plist_format: Default::default(),
            include_comments: true,
        });

        let toml_text = match draft.to_toml_string() {
            Ok(text) => text,
            Err(err) => {
                error!(error = %err, file = %config_path.display(), "failed to serialize polyglot.toml");
                if let Some(proj) = self.model.projects.get_mut(project_ix) {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
                cx.notify();
                return;
            }
        };

        self.last_self_save = Some((config_path.clone(), Instant::now()));
        if let Err(err) = self.model.save_file(&config_path, &toml_text) {
            error!(error = %err, file = %config_path.display(), "failed to save polyglot.toml");
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return;
        }

        if self.model.active_file().is_some_and(|p| p == &config_path) {
            self.last_synced_source_text = Some((config_path.clone(), toml_text.clone()));
            self.source_editor.update(cx, |editor, cx| {
                editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                editor.set_value(toml_text, window, cx);
            });
            self.config_editor.update(cx, |cfg, cx| {
                cfg.load_from_path(&config_path, window, cx);
            });
            self.sync_config_editor_readonly(cx);
        }

        let _ = self.model.reload_project(project_ix);
        self.refresh_tree(cx);
        self.rebuild_watchers(window, cx);

        if self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured)
        {
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.status = CompileStatus::Dirty;
            }
            cx.notify();
            self.schedule_compile(project_ix, Duration::ZERO, window, cx);
        } else {
            cx.notify();
        }
    }

    fn load_output_into_editor(
        &mut self,
        target_ix: usize,
        file_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(proj) = self.model.active_project_mut() {
            proj.set_active_output(target_ix, file_ix);
        }
        self.sync_active_output_editor(window, cx);
        cx.notify();
    }

    fn sync_active_output_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, lang) = if let Some((target, file)) = self.model.active_output_file() {
            (
                file.content.clone(),
                PolyglotLanguage::from_target_file(target.format, &file.relative_path),
            )
        } else {
            (
                t(keys::EDITOR_PLACEHOLDER_OUTPUT),
                PolyglotLanguage::PlainText,
            )
        };

        self.output_editor.update(cx, |editor, cx| {
            editor.set_highlighter(lang.as_str(), cx);
            editor.set_value(text, window, cx);
        });
    }

    fn on_source_editor_event(
        &mut self,
        state: &Entity<EditorState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        // Prevent user or programmatic editor updates from overwriting disk while the AI agent
        // holds write control of the active project.
        if self.is_active_project_ai_locked() {
            return;
        }
        let Some(project_ix) = self.model.active_project_ix else {
            return;
        };
        let Some(active_file) = self.model.active_file().cloned() else {
            return;
        };

        let text = state.read(cx).value().to_string();
        if self
            .last_synced_source_text
            .as_ref()
            .is_some_and(|(p, prev)| p == &active_file && prev == &text)
        {
            return;
        }
        self.last_synced_source_text = Some((active_file.clone(), text.clone()));
        self.last_self_save = Some((active_file.clone(), Instant::now()));
        if let Err(err) = self.model.save_file(&active_file, &text) {
            error!(error = %err, file = %active_file.display(), "auto-save failed");
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return;
        }

        if active_file
            .file_name()
            .is_some_and(|n| n == "polyglot.toml")
        {
            if let Err(err) = self.model.reload_project(project_ix) {
                if let Some(proj) = self.model.projects.get_mut(project_ix) {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
                cx.notify();
                return;
            }
            self.refresh_tree(cx);
            self.rebuild_watchers(window, cx);
        }

        let is_configured = self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured);
        if is_configured {
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.status = CompileStatus::Dirty;
            }
            cx.notify();
            self.schedule_compile(
                project_ix,
                Duration::from_millis(COMPILE_DEBOUNCE_MS),
                window,
                cx,
            );
        } else {
            cx.notify();
        }
    }

    fn schedule_compile(
        &mut self,
        project_ix: usize,
        debounce: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        if !proj.is_configured || self.is_project_ai_running(&proj.config_path) {
            return;
        }
        let config_path = proj.config_path.clone();
        let project_key = canonical_config_key(&config_path);
        let project_key_for_task = project_key.clone();
        let rt = self.tokio_rt.clone();

        let task = cx.spawn_in(window, async move |this, cx| {
            if !debounce.is_zero() {
                cx.background_executor().timer(debounce).await;
            }

            let _ = this.update(cx, |studio, cx| {
                if let Some(ix) = studio.project_index_by_key(&project_key_for_task)
                    && let Some(proj) = studio.model.projects.get_mut(ix)
                {
                    proj.status = CompileStatus::Compiling;
                    cx.notify();
                }
            });

            let result = cx
                .background_spawn(
                    async move { rt.block_on(compile_and_write_async(config_path, true)) },
                )
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                let Some(ix) = studio.project_index_by_key(&project_key_for_task) else {
                    return;
                };
                match result {
                    Ok((cfg, report)) => {
                        studio.model.apply_compile_result(ix, cfg, report);
                        if let Some((target_id, rel_path)) =
                            studio.pending_output_restore.remove(&project_key_for_task)
                            && let Some(proj) = studio.model.projects.get_mut(ix)
                            && let Some((t_ix, f_ix)) = proj.report.as_ref().and_then(|r| {
                                r.targets.iter().enumerate().find_map(|(ti, t)| {
                                    if t.target_id != target_id {
                                        return None;
                                    }
                                    t.files
                                        .iter()
                                        .position(|f| f.relative_path == rel_path)
                                        .map(|fi| (ti, fi))
                                })
                            })
                        {
                            proj.set_active_output(t_ix, f_ix);
                        }
                        studio.refresh_tree(cx);
                        if studio.model.active_project_ix == Some(ix) {
                            studio.sync_project_summary_view(false, window, cx);
                            if studio.model.is_viewing_output() {
                                studio.sync_active_output_editor(window, cx);
                            }
                        }
                    }
                    Err(err) => {
                        if let Some(proj) = studio.model.projects.get_mut(ix) {
                            proj.last_compile_error = Some(err.to_string());
                            proj.status = CompileStatus::Errors(1);
                        }
                        if studio.model.active_project_ix == Some(ix) {
                            studio.sync_project_summary_view(false, window, cx);
                        }
                    }
                }
                cx.notify();
            });
        });

        self.compile_tasks.insert(project_key, task);
    }

    fn rebuild_watchers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.projects.is_empty() {
            self._watcher = None;
            self.watch_task = None;
            return;
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<PathBuf>();

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res
                && !event.kind.is_access()
            {
                for p in event.paths {
                    if p.extension()
                        .is_some_and(|e| e == "mf2" || e == "ftl" || e == "toml")
                    {
                        let _ = tx.send(p);
                    }
                }
            }
        });

        match watcher_res {
            Ok(mut watcher) => {
                for proj in &self.model.projects {
                    let source_dir = proj.root_dir.join(&proj.config.project.source_dir);
                    if source_dir.exists() {
                        let _ = watcher.watch(&source_dir, RecursiveMode::Recursive);
                    }
                    let _ = watcher.watch(&proj.config_path, RecursiveMode::NonRecursive);
                }
                self._watcher = Some(watcher);
            }
            Err(err) => {
                warn!(error = %err, "failed to initialize filesystem watcher");
                self._watcher = None;
                return;
            }
        }

        self.watch_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(first_path) = rx.recv().await {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut batch = vec![first_path];
                while let Ok(p) = rx.try_recv() {
                    if !batch.contains(&p) {
                        batch.push(p);
                    }
                }

                let _ = this.update_in(cx, |studio, window, cx| {
                    let mut projects_to_compile = Vec::new();
                    for changed_path in batch {
                        if let Some((saved_path, saved_at)) = &studio.last_self_save
                            && saved_path == &changed_path
                            && saved_at.elapsed() < Duration::from_millis(600)
                        {
                            continue;
                        }
                        let affected_ix = studio
                            .model
                            .projects
                            .iter()
                            .position(|p| changed_path.starts_with(&p.root_dir));
                        if let Some(proj_ix) = affected_ix {
                            let Some(cfg_path) = studio
                                .model
                                .projects
                                .get(proj_ix)
                                .map(|p| p.config_path.clone())
                            else {
                                continue;
                            };
                            // Ignore events belonging to any project currently under AI control
                            // (or inside its short post-turn FSEvents grace window).
                            if studio.is_project_watch_muted(&cfg_path) {
                                continue;
                            }
                            let is_active_file = studio
                                .model
                                .projects
                                .get(proj_ix)
                                .and_then(|p| p.active_file.as_ref())
                                == Some(&changed_path);
                            if is_active_file
                                && studio.model.active_project_ix == Some(proj_ix)
                                && !studio.model.is_viewing_output()
                            {
                                studio.load_file_into_editor(&changed_path, window, cx);
                            }
                            let _ = studio.model.reload_project(proj_ix);
                            studio.refresh_tree(cx);
                            if !projects_to_compile.contains(&proj_ix) {
                                projects_to_compile.push(proj_ix);
                            }
                        }
                    }
                    for proj_ix in projects_to_compile {
                        studio.schedule_compile(proj_ix, Duration::from_millis(20), window, cx);
                    }
                });
            }
        }));
    }

    fn on_open_project_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |studio, window, cx| {
                    if let Err(err) = studio.open_project_path(&dir, window, cx) {
                        warn!(error = %err, dir = %dir.display(), "failed to open project folder");
                        let detail = if !dir.join("polyglot.toml").exists() {
                            tf(
                                keys::DIALOG_OPEN_ERROR_MISSING_CONFIG,
                                &[("dir", dir.display().to_string().into())],
                            )
                        } else {
                            err.to_string()
                        };
                        window.open_dialog(cx, move |dialog, _, cx| {
                            dialog
                                .title(t(keys::DIALOG_OPEN_ERROR_TITLE))
                                .w(px(460.))
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().foreground)
                                        .child(detail.clone()),
                                )
                        });
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn on_new_project_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |studio, window, cx| {
                    let config_path = dir.join("polyglot.toml");
                    let created_new = if !config_path.exists() {
                        match create_empty_project(&dir) {
                            Ok(_) => true,
                            Err(err) => {
                                warn!(error = %err, dir = %dir.display(), "failed to scaffold new project");
                                let detail = err.to_string();
                                window.open_dialog(cx, move |dialog, _, cx| {
                                    dialog
                                        .title(t(keys::DIALOG_NEW_PROJECT_ERROR_TITLE))
                                        .w(px(460.))
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(cx.theme().foreground)
                                                .child(detail.clone()),
                                        )
                                });
                                cx.notify();
                                return;
                            }
                        }
                    } else {
                        false
                    };

                    // Always drop the user into the GUI editor for a newly created project
                    // without overriding their saved config editor mode preference.
                    studio
                        .force_gui_config_paths
                        .insert(canonical_config_key(&config_path));
                    if let Err(err) = studio.open_project_path(&dir, window, cx) {
                        warn!(error = %err, dir = %dir.display(), "failed to open new project");
                        let detail = err.to_string();
                        window.open_dialog(cx, move |dialog, _, cx| {
                            dialog
                                .title(t(keys::DIALOG_NEW_PROJECT_ERROR_TITLE))
                                .w(px(460.))
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().foreground)
                                        .child(detail.clone()),
                                )
                        });
                    } else {
                        if studio.model.active_file() != Some(&config_path) {
                            studio.load_file_into_editor(&config_path, window, cx);
                            studio.refresh_tree(cx);
                        }
                        if created_new {
                            info!(dir = %dir.display(), "created new Polyglot project");
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn on_open_settings_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_dialog(0, window, cx);
    }

    fn open_new_file_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }
        let Some(ext) = self.model.project_source_extension(project_ix) else {
            return;
        };

        self.file_dialog_error = None;
        let placeholder = tf(keys::DIALOG_NEW_FILE_PLACEHOLDER, &[("ext", ext.into())]);
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        name_input.read(cx).focus_handle(cx).focus(window, cx);

        let locale_for_enter = locale.clone();
        self.file_dialog_sub = Some(cx.subscribe_in(
            &name_input,
            window,
            move |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    if this.file_dialog_error.is_some() {
                        this.file_dialog_error = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let raw = state.read(cx).value().to_string();
                    this.submit_new_locale_file(project_ix, &locale_for_enter, &raw, window, cx);
                }
                _ => {}
            },
        ));

        let studio = cx.entity().clone();
        let title = tf(
            keys::DIALOG_NEW_FILE_TITLE,
            &[("locale", locale.as_str().into())],
        );
        let hint = tf(keys::DIALOG_NEW_FILE_HINT, &[("ext", ext.into())]);
        let locale_for_btn = locale;
        let input_for_btn = name_input.clone();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let studio_create = studio.clone();
            let input_create = input_for_btn.clone();
            let locale_create = locale_for_btn.clone();

            dialog
                .title(title.clone())
                .w(px(420.))
                .child(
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
                                .child(
                                    Input::new(&name_input)
                                        .accessibility_id("dialog.new-file.name")
                                        .aria_label(t(keys::DIALOG_NEW_FILE_LABEL))
                                        .small(),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(hint.clone()),
                        )
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("new-file-cancel-btn")
                                .accessibility_id("dialog.new-file.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_CANCEL))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("new-file-create-btn")
                                .accessibility_id("dialog.new-file.create")
                                .small()
                                .primary()
                                .icon(IconName::FilePlus)
                                .label(t(keys::DIALOG_NEW_FILE_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_NEW_FILE_CREATE))
                                .on_click(move |_, window, cx| {
                                    let raw = input_create.read(cx).value().to_string();
                                    studio_create.update(cx, |s, cx| {
                                        s.submit_new_locale_file(
                                            project_ix,
                                            &locale_create,
                                            &raw,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        ),
                )
        });
    }

    fn submit_new_locale_file(
        &mut self,
        project_ix: usize,
        locale: &str,
        raw_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.model.create_locale_file(project_ix, locale, raw_name) {
            Ok(new_path) => {
                self.file_dialog_error = None;
                self.file_dialog_sub = None;
                window.close_dialog(cx);

                if self.model.active_project_ix != Some(project_ix) {
                    self.save_active_chat_draft(cx);
                    self.model.select_project(project_ix);
                    self.restore_active_chat_draft(window, cx);
                }
                self.load_file_into_editor(&new_path, window, cx);
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn open_rename_file_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        old_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }
        let Some(ext) = self.model.project_source_extension(project_ix) else {
            return;
        };

        let current_name = old_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        self.file_dialog_error = None;
        let name_input = cx.new(|cx| InputState::new(window, cx).default_value(current_name));
        name_input.read(cx).focus_handle(cx).focus(window, cx);

        let locale_for_enter = locale.clone();
        let path_for_enter = old_path.clone();
        self.file_dialog_sub = Some(cx.subscribe_in(
            &name_input,
            window,
            move |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    if this.file_dialog_error.is_some() {
                        this.file_dialog_error = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let raw = state.read(cx).value().to_string();
                    this.submit_rename_locale_file(
                        project_ix,
                        &locale_for_enter,
                        &path_for_enter,
                        &raw,
                        window,
                        cx,
                    );
                }
                _ => {}
            },
        ));

        let studio = cx.entity().clone();
        let hint = tf(keys::DIALOG_RENAME_FILE_HINT, &[("ext", ext.into())]);
        let input_for_btn = name_input.clone();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let studio_rename = studio.clone();
            let input_rename = input_for_btn.clone();
            let locale_rename = locale.clone();
            let path_rename = old_path.clone();

            dialog
                .title(t(keys::DIALOG_RENAME_FILE_TITLE))
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(t(keys::DIALOG_RENAME_FILE_LABEL)),
                        )
                        .child(
                            div()
                                .id("dialog-rename-file-input-wrap")
                                .tooltip(text_tooltip(t(keys::TOOLTIP_DIALOG_RENAME_FILE_INPUT)))
                                .child(
                                    Input::new(&name_input)
                                        .accessibility_id("dialog.rename-file.name")
                                        .aria_label(t(keys::DIALOG_RENAME_FILE_LABEL))
                                        .small(),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(hint.clone()),
                        )
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("rename-file-cancel-btn")
                                .accessibility_id("dialog.rename-file.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_CANCEL))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("rename-file-confirm-btn")
                                .accessibility_id("dialog.rename-file.confirm")
                                .small()
                                .primary()
                                .icon(IconName::Pencil)
                                .label(t(keys::DIALOG_RENAME_FILE_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_RENAME_FILE_CONFIRM))
                                .on_click(move |_, window, cx| {
                                    let raw = input_rename.read(cx).value().to_string();
                                    studio_rename.update(cx, |s, cx| {
                                        s.submit_rename_locale_file(
                                            project_ix,
                                            &locale_rename,
                                            &path_rename,
                                            &raw,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        ),
                )
        });
    }

    fn submit_rename_locale_file(
        &mut self,
        project_ix: usize,
        locale: &str,
        old_path: &Path,
        new_raw_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_active_file = self.model.active_project_ix == Some(project_ix)
            && !self.model.is_viewing_output()
            && self.model.active_file().is_some_and(|p| p == old_path);

        match self
            .model
            .rename_locale_file(project_ix, locale, old_path, new_raw_name)
        {
            Ok(new_path) => {
                self.file_dialog_error = None;
                self.file_dialog_sub = None;
                window.close_dialog(cx);

                if was_active_file {
                    self.load_file_into_editor(&new_path, window, cx);
                }
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn open_delete_file_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .projects
            .get(project_ix)
            .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }

        self.file_dialog_error = None;
        self.file_dialog_sub = None;

        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let message = tf(
            keys::DIALOG_DELETE_FILE_MESSAGE,
            &[
                ("name", file_name.into()),
                ("locale", locale.as_str().into()),
            ],
        );
        let studio = cx.entity().clone();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let studio_delete = studio.clone();
            let path_delete = path.clone();

            dialog
                .title(t(keys::DIALOG_DELETE_FILE_TITLE))
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().foreground)
                                .child(message.clone()),
                        )
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("delete-file-cancel-btn")
                                .accessibility_id("dialog.delete-file.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_CANCEL))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("delete-file-confirm-btn")
                                .accessibility_id("dialog.delete-file.confirm")
                                .small()
                                .danger()
                                .icon(IconName::Trash)
                                .label(t(keys::DIALOG_DELETE_FILE_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_DELETE_FILE_CONFIRM))
                                .on_click(move |_, window, cx| {
                                    studio_delete.update(cx, |s, cx| {
                                        s.confirm_delete_locale_file(
                                            project_ix,
                                            &path_delete,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        ),
                )
        });
    }

    fn confirm_delete_locale_file(
        &mut self,
        project_ix: usize,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.model.delete_locale_file(project_ix, path) {
            Ok(fallback) => {
                self.file_dialog_error = None;
                window.close_dialog(cx);

                if let Some(next_path) = fallback
                    && self.model.active_project_ix == Some(project_ix)
                    && !self.model.is_viewing_output()
                {
                    self.load_file_into_editor(&next_path, window, cx);
                }
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn open_delete_locale_dialog(
        &mut self,
        project_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        if self.is_project_ai_running(&proj.config_path)
            || proj
                .config
                .project
                .source_locale
                .eq_ignore_ascii_case(&locale)
        {
            return;
        }
        let project_name = proj.config.project.name.clone();
        self.file_dialog_error = None;
        let studio_entity = cx.entity().clone();
        let message = tf(
            keys::DIALOG_DELETE_LOCALE_MESSAGE,
            &[
                ("locale", locale.as_str().into()),
                ("project", project_name.as_str().into()),
            ],
        );

        window.open_dialog(cx, move |dialog, _window, cx| {
            let err_msg = studio_entity.read(cx).file_dialog_error.clone();
            let studio_delete = studio_entity.clone();
            let locale_delete = locale.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_LOCALE_TITLE))
                .w(px(440.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().foreground)
                                .child(message.clone()),
                        )
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("delete-locale-cancel-btn")
                                .accessibility_id("dialog.delete-locale.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_CANCEL))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("delete-locale-confirm-btn")
                                .accessibility_id("dialog.delete-locale.confirm")
                                .small()
                                .danger()
                                .icon(IconName::Trash)
                                .label(t(keys::DIALOG_DELETE_LOCALE_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_DELETE_LOCALE_CONFIRM))
                                .on_click(move |_, window, cx| {
                                    studio_delete.update(cx, |s, cx| {
                                        s.confirm_delete_target_locale(
                                            project_ix,
                                            &locale_delete,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        ),
                )
        });
    }

    fn confirm_delete_target_locale(
        &mut self,
        project_ix: usize,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.model.delete_target_locale(project_ix, locale) {
            Ok(fallback) => {
                self.file_dialog_error = None;
                window.close_dialog(cx);

                if let Some(next_path) = fallback
                    && self.model.active_project_ix == Some(project_ix)
                    && !self.model.is_viewing_output()
                {
                    self.load_file_into_editor(&next_path, window, cx);
                }
                if self.model.active_project_ix == Some(project_ix)
                    && let Some(cfg_path) = self
                        .model
                        .projects
                        .get(project_ix)
                        .map(|p| p.config_path.clone())
                {
                    if self.model.active_file().is_some_and(|p| p == &cfg_path) {
                        self.load_file_into_editor(&cfg_path, window, cx);
                    } else {
                        self.config_editor.update(cx, |cfg, cx| {
                            cfg.load_from_path(&cfg_path, window, cx);
                        });
                        self.sync_config_editor_readonly(cx);
                    }
                }
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn open_remove_target_dialog(
        &mut self,
        project_ix: usize,
        display_name: String,
        target_ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target_ids.is_empty()
            || self
                .model
                .projects
                .get(project_ix)
                .is_none_or(|p| self.is_project_ai_running(&p.config_path))
        {
            return;
        }

        self.file_dialog_error = None;
        self.file_dialog_sub = None;

        let message = tf(
            keys::DIALOG_REMOVE_TARGET_MESSAGE,
            &[("name", display_name.as_str().into())],
        );
        let output_paths = self
            .model
            .target_output_paths_preview(project_ix, &target_ids);
        let studio = cx.entity().clone();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let err_msg = studio.read(cx).file_dialog_error.clone();
            let studio_remove = studio.clone();
            let ids_remove = target_ids.clone();
            let paths_list = output_paths.clone();

            dialog
                .title(t(keys::DIALOG_REMOVE_TARGET_TITLE))
                .w(px(440.))
                .child(
                    v_flex()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().foreground)
                                .child(message.clone()),
                        )
                        .when(!paths_list.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .gap_0p5()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .bg(cx.theme().secondary.opacity(0.4))
                                    .children(paths_list.into_iter().map(|path| {
                                        div()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().muted_foreground)
                                            .truncate()
                                            .child(path)
                                    })),
                            )
                        })
                        .when_some(err_msg, |col, err| {
                            col.child(div().text_xs().text_color(cx.theme().danger).child(err))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("remove-target-cancel-btn")
                                .accessibility_id("dialog.remove-target.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_CANCEL))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("remove-target-confirm-btn")
                                .accessibility_id("dialog.remove-target.confirm")
                                .small()
                                .danger()
                                .icon(IconName::Trash)
                                .label(t(keys::DIALOG_REMOVE_TARGET_BTN))
                                .tooltip(t(keys::TOOLTIP_DIALOG_REMOVE_TARGET_CONFIRM))
                                .on_click(move |_, window, cx| {
                                    studio_remove.update(cx, |s, cx| {
                                        s.confirm_remove_output_targets(
                                            project_ix,
                                            &ids_remove,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        ),
                )
        });
    }

    fn confirm_remove_output_targets(
        &mut self,
        project_ix: usize,
        target_ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(cfg_path) = self
            .model
            .projects
            .get(project_ix)
            .map(|p| p.config_path.clone())
        {
            self.last_self_save = Some((cfg_path, Instant::now()));
        }

        match self.model.remove_output_targets(project_ix, target_ids) {
            Ok((config_path, toml_text, removed_active_output)) => {
                self.file_dialog_error = None;
                window.close_dialog(cx);

                if self.model.active_file().is_some_and(|p| p == &config_path) {
                    self.last_synced_source_text = Some((config_path.clone(), toml_text.clone()));
                    self.source_editor.update(cx, |editor, cx| {
                        editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                        editor.set_value(toml_text, window, cx);
                    });
                    self.config_editor.update(cx, |cfg, cx| {
                        cfg.load_from_path(&config_path, window, cx);
                    });
                    self.sync_config_editor_readonly(cx);
                }

                let _ = self.model.reload_project(project_ix);

                if removed_active_output && self.model.active_project_ix == Some(project_ix) {
                    self.load_file_into_editor(&config_path, window, cx);
                }

                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);

                if self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.is_configured)
                {
                    if let Some(proj) = self.model.projects.get_mut(project_ix) {
                        proj.status = CompileStatus::Dirty;
                    }
                    cx.notify();
                    self.schedule_compile(project_ix, Duration::ZERO, window, cx);
                } else {
                    cx.notify();
                }
            }
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn open_settings_dialog(
        &mut self,
        initial_tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_active_tab = initial_tab.min(1);
        self.settings_key_error = None;

        // Create (or clear) the AI providers search filter input so reopening starts unfiltered.
        let search_input = if let Some(existing) = self.settings_provider_search.clone() {
            existing.update(cx, |inp, cx| {
                inp.set_value("", window, cx);
                inp.set_placeholder(t(keys::SETTINGS_AI_SEARCH_PLACEHOLDER), window, cx);
            });
            existing
        } else {
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(t(keys::SETTINGS_AI_SEARCH_PLACEHOLDER))
                    .clean_on_escape()
            });
            self.settings_provider_search = Some(state.clone());
            state
        };
        self.settings_provider_search_sub = Some(cx.subscribe_in(
            &search_input,
            window,
            |_this, _state, event, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));

        // Pre-create masked InputState entities for every configurable AI provider.
        let configurable = all_configurable_providers();
        for provider in &configurable {
            let Some(env_name) = provider.key_env else {
                continue;
            };
            let source = self.ai_keystore.key_source(env_name, process_env);
            let placeholder = match source {
                KeySource::Keyring => t(keys::SETTINGS_AI_KEY_PLACEHOLDER_SAVED),
                KeySource::Env => t(keys::SETTINGS_AI_KEY_PLACEHOLDER_ENV),
                KeySource::None => t(keys::SETTINGS_AI_KEY_PLACEHOLDER),
            };
            if let Some(existing) = self.settings_key_inputs.get(env_name).cloned() {
                existing.update(cx, |input, cx| {
                    input.set_placeholder(placeholder, window, cx);
                });
            } else {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder(placeholder)
                });
                self.settings_key_inputs.insert(env_name, state);
            }
        }

        let studio = cx.entity().clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let active_tab = studio.read(cx).settings_active_tab;
            let current_pref = studio.read(cx).settings.theme;
            let current_palette = studio.read(cx).settings.palette;
            let studio_for_tabs = studio.clone();

            let tab_body = if active_tab == 0 {
                let studio_for_mode = studio.clone();
                v_flex()
                    .gap_4()
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .child(t(keys::SETTINGS_APPEARANCE_HEADING)),
                                    )
                                    .child(Tag::secondary().small().child(current_pref.label())),
                            )
                            .child(
                                TabBar::new("settings-theme-tabs")
                                    .segmented()
                                    .selected_index(current_pref.index())
                                    .children(ThemePreference::ALL.iter().map(|pref| {
                                        let mode_label = pref.label();
                                        let mode_tip = tf(
                                            keys::TOOLTIP_SETTINGS_THEME_MODE,
                                            &[("mode", mode_label.as_str().into())],
                                        );
                                        Tab::new()
                                            .accessibility_id(format!(
                                                "settings.appearance.theme.{}",
                                                pref.slug()
                                            ))
                                            .aria_label(mode_label.clone())
                                            .tooltip(text_tooltip(mode_tip))
                                            .label(mode_label)
                                    }))
                                    .on_click(move |ix, window, cx| {
                                        let chosen = ThemePreference::from_index(*ix);
                                        studio_for_mode.update(cx, |studio, cx| {
                                            studio.settings.theme = chosen;
                                            chosen.apply(
                                                studio.settings.palette,
                                                Some(window),
                                                cx,
                                            );
                                            if let Err(err) = studio.settings.save() {
                                                warn!(error = %err, "failed to save GUI settings");
                                            }
                                            cx.notify();
                                        });
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(current_pref.description()),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .child(t(keys::SETTINGS_PALETTE_HEADING)),
                                    )
                                    .child(
                                        Tag::secondary()
                                            .small()
                                            .child(current_palette.display_name()),
                                    ),
                            )
                            .child(
                                div()
                                    .id("palette-list-scroll")
                                    .h(px(280.))
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .rounded(cx.theme().radius)
                                    .overflow_y_scrollbar()
                                    .p_1()
                                    .child(v_flex().gap_0p5().children(
                                        ThemePalette::ALL.iter().enumerate().map(
                                            |(ix, &palette)| {
                                                let is_selected = palette == current_palette;
                                                let (dark_bg, dark_acc, light_bg, light_acc) =
                                                    palette.preview_swatches();
                                                let studio_for_palette = studio.clone();
                                                let palette_name = palette.display_name();
                                                let palette_tip = tf(
                                                    keys::TOOLTIP_SETTINGS_PALETTE,
                                                    &[("palette", palette_name.as_str().into())],
                                                );

                                                ListItem::new(("palette-opt", ix))
                                                    .accessibility_id(format!(
                                                        "settings.appearance.palette.{}",
                                                        palette.slug()
                                                    ))
                                                    .accessibility_label(palette_name)
                                                    .tooltip(text_tooltip(palette_tip))
                                                    .h(px(32.))
                                                    .px_2()
                                                    .rounded(cx.theme().radius)
                                                    .selected(is_selected)
                                                    .on_click(move |_, window, cx| {
                                                        studio_for_palette.update(
                                                            cx,
                                                            |studio, cx| {
                                                                studio.settings.palette = palette;
                                                                studio.settings.theme.apply(
                                                                    palette,
                                                                    Some(window),
                                                                    cx,
                                                                );
                                                                if let Err(err) =
                                                                    studio.settings.save()
                                                                {
                                                                    warn!(error = %err, "failed to save GUI settings");
                                                                }
                                                                cx.notify();
                                                            },
                                                        );
                                                    })
                                                    .child(
                                                        h_flex()
                                                            .w_full()
                                                            .items_center()
                                                            .justify_between()
                                                            .child(
                                                                h_flex()
                                                                    .items_center()
                                                                    .gap_2p5()
                                                                    .child(
                                                                        h_flex()
                                                                            .items_center()
                                                                            .gap_1()
                                                                            .child(swatch_dot(dark_bg, cx))
                                                                            .child(swatch_dot(dark_acc, cx))
                                                                            .child(swatch_dot(light_bg, cx))
                                                                            .child(swatch_dot(light_acc, cx)),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .when(is_selected, |d| {
                                                                                d.font_semibold()
                                                                            })
                                                                            .child(palette.display_name()),
                                                                    ),
                                                            )
                                                            .when(is_selected, |row| {
                                                                row.child(
                                                                    Icon::new(IconName::Check)
                                                                        .size_4()
                                                                        .text_color(cx.theme().primary),
                                                                )
                                                            }),
                                                    )
                                            },
                                        ),
                                    )),
                            ),
                    )
                    .into_any_element()
            } else {
                let backend_err = studio
                    .read(cx)
                    .ai_keystore
                    .backend_error()
                    .map(str::to_owned);
                let save_err = studio.read(cx).settings_key_error.clone();
                let keystore_writable = studio.read(cx).ai_keystore.is_available();
                let search_entity = search_input.clone();
                let search_query = search_entity.read(cx).value().trim().to_lowercase();
                let providers = all_configurable_providers();
                let filtered_rows: Vec<_> = providers
                    .into_iter()
                    .enumerate()
                    .filter_map(|(ix, provider)| {
                        let env_name = provider.key_env?;
                        if !search_query.is_empty()
                            && !provider.label.to_lowercase().contains(&search_query)
                            && !provider.kind.as_str().to_lowercase().contains(&search_query)
                            && !env_name.to_lowercase().contains(&search_query)
                        {
                            return None;
                        }
                        let input_entity = studio
                            .read(cx)
                            .settings_key_inputs
                            .get(env_name)
                            .cloned()?;
                        let source = studio
                            .read(cx)
                            .ai_keystore
                            .key_source(env_name, process_env);
                        let badge = match source {
                            KeySource::Keyring => Tag::primary()
                                .small()
                                .child(t(keys::SETTINGS_AI_SOURCE_KEYRING)),
                            KeySource::Env => Tag::secondary()
                                .small()
                                .outline()
                                .child(t(keys::SETTINGS_AI_SOURCE_ENV)),
                            KeySource::None => Tag::secondary()
                                .small()
                                .child(t(keys::SETTINGS_AI_SOURCE_NONE)),
                        };
                        let studio_save = studio.clone();
                        let input_save = input_entity.clone();
                        let studio_remove = studio.clone();
                        let input_remove = input_entity.clone();
                        let key_input_tip = tf(
                            keys::TOOLTIP_SETTINGS_AI_KEY_INPUT,
                            &[
                                ("provider", provider.label.as_str().into()),
                                ("env", env_name.into()),
                            ],
                        );
                        let key_save_tip = tf(
                            keys::TOOLTIP_SETTINGS_AI_KEY_SAVE,
                            &[("provider", provider.label.as_str().into())],
                        );
                        let key_remove_tip = tf(
                            keys::TOOLTIP_SETTINGS_AI_KEY_REMOVE,
                            &[("provider", provider.label.as_str().into())],
                        );

                        Some(
                            v_flex()
                                .id(("ai-provider-key-row", ix))
                                .gap_1p5()
                                .p_2()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(cx.theme().background)
                                .child(
                                    h_flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_semibold()
                                                        .child(provider.label),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(env_name),
                                                ),
                                        )
                                        .child(badge),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .id(("ai-provider-key-input-wrap", ix))
                                                .flex_1()
                                                .min_w_0()
                                                .tooltip(text_tooltip(key_input_tip.clone()))
                                                .child(
                                                    Input::new(&input_entity)
                                                        .accessibility_id(format!(
                                                            "settings.ai.provider.{ix}.key-input"
                                                        ))
                                                        .aria_label(key_input_tip)
                                                        .small()
                                                        .mask_toggle()
                                                        .disabled(!keystore_writable),
                                                ),
                                        )
                                        .child(
                                            Button::new(("save-key-btn", ix))
                                                .accessibility_id(format!(
                                                    "settings.ai.provider.{ix}.save"
                                                ))
                                                .small()
                                                .primary()
                                                .disabled(!keystore_writable)
                                                .label(t(keys::SETTINGS_AI_KEY_SAVE))
                                                .tooltip(key_save_tip)
                                                .on_click(move |_, window, cx| {
                                                    let raw =
                                                        input_save.read(cx).value().to_string();
                                                    if raw.trim().is_empty() {
                                                        return;
                                                    }
                                                    studio_save.update(cx, |studio, cx| {
                                                        match studio
                                                            .ai_keystore
                                                            .set_key(env_name, &raw)
                                                        {
                                                            Ok(()) => {
                                                                studio.settings_key_error = None;
                                                                input_save.update(cx, |inp, cx| {
                                                                    inp.set_value("", window, cx);
                                                                    inp.set_placeholder(
                                                                        t(keys::SETTINGS_AI_KEY_PLACEHOLDER_SAVED),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                });
                                                                studio.refresh_ai_models(
                                                                    window, cx,
                                                                );
                                                            }
                                                            Err(err) => {
                                                                studio.settings_key_error =
                                                                    Some(err.to_string());
                                                            }
                                                        }
                                                        cx.notify();
                                                    });
                                                }),
                                        )
                                        .when(source == KeySource::Keyring, |row| {
                                            row.child(
                                                Button::new(("remove-key-btn", ix))
                                                    .accessibility_id(format!(
                                                        "settings.ai.provider.{ix}.remove"
                                                    ))
                                                    .small()
                                                    .ghost()
                                                    .icon(IconName::Trash)
                                                    .label(t(keys::SETTINGS_AI_KEY_REMOVE))
                                                    .tooltip(key_remove_tip)
                                                    .on_click(move |_, window, cx| {
                                                        studio_remove.update(cx, |studio, cx| {
                                                            match studio
                                                                .ai_keystore
                                                                .remove_key(env_name)
                                                            {
                                                                Ok(()) => {
                                                                    studio.settings_key_error =
                                                                        None;
                                                                    let next_src = studio
                                                                        .ai_keystore
                                                                        .key_source(
                                                                            env_name,
                                                                            process_env,
                                                                        );
                                                                    let next_ph = match next_src {
                                                                        KeySource::Env => t(keys::SETTINGS_AI_KEY_PLACEHOLDER_ENV),
                                                                        _ => t(keys::SETTINGS_AI_KEY_PLACEHOLDER),
                                                                    };
                                                                    input_remove.update(
                                                                        cx,
                                                                        |inp, cx| {
                                                                            inp.set_placeholder(
                                                                                next_ph, window,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    );
                                                                    studio.refresh_ai_models(
                                                                        window, cx,
                                                                    );
                                                                }
                                                                Err(err) => {
                                                                    studio.settings_key_error =
                                                                        Some(err.to_string());
                                                                }
                                                            }
                                                            cx.notify();
                                                        });
                                                    }),
                                            )
                                        }),
                                ),
                        )
                    })
                    .collect();

                v_flex()
                    .gap_2p5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::SETTINGS_AI_KEYS_DESC)),
                    )
                    .when_some(backend_err, |col, err| {
                        col.child(
                            div()
                                .px_2p5()
                                .py_2()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().warning.opacity(0.45))
                                .bg(cx.theme().warning.opacity(0.10))
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child(tf(
                                    keys::SETTINGS_AI_KEYRING_UNAVAILABLE,
                                    &[("error", err.into())],
                                )),
                        )
                    })
                    .when_some(save_err, |col, err| {
                        col.child(
                            div()
                                .px_2p5()
                                .py_1p5()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().danger.opacity(0.45))
                                .bg(cx.theme().danger.opacity(0.10))
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(tf(keys::SETTINGS_AI_SAVE_ERROR, &[("error", err.into())])),
                        )
                    })
                    .child(
                        div()
                            .id("settings-ai-search-wrap")
                            .tooltip(text_tooltip(t(keys::TOOLTIP_SETTINGS_AI_SEARCH)))
                            .child(
                                Input::new(&search_entity)
                                    .accessibility_id("settings.ai.search")
                                    .aria_label(t(keys::TOOLTIP_SETTINGS_AI_SEARCH))
                                    .small()
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .size_3p5()
                                            .text_color(cx.theme().muted_foreground),
                                    )
                                    .cleanable(true),
                            ),
                    )
                    .child(
                        div()
                            .id("ai-provider-keys-scroll")
                            .h(px(304.))
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .overflow_y_scrollbar()
                            .p_2()
                            .child(if filtered_rows.is_empty() {
                                v_flex()
                                    .py_8()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(t(keys::SETTINGS_AI_SEARCH_EMPTY)),
                                    )
                                    .into_any_element()
                            } else {
                                v_flex()
                                    .gap_2p5()
                                    .children(filtered_rows)
                                    .into_any_element()
                            }),
                    )
                    .into_any_element()
            };

            dialog
                .title(t(keys::DIALOG_SETTINGS_TITLE))
                .w(px(600.))
                .child(
                    v_flex()
                        .gap_3()
                        .py_1()
                        .child(
                            TabBar::new("settings-section-tabs")
                                .segmented()
                                .selected_index(active_tab)
                                .child(
                                    Tab::new()
                                        .accessibility_id("settings.tab.appearance")
                                        .aria_label(t(keys::SETTINGS_TAB_APPEARANCE))
                                        .tooltip(text_tooltip(t(
                                            keys::TOOLTIP_SETTINGS_TAB_APPEARANCE,
                                        )))
                                        .label(t(keys::SETTINGS_TAB_APPEARANCE)),
                                )
                                .child(
                                    Tab::new()
                                        .accessibility_id("settings.tab.ai-providers")
                                        .aria_label(t(keys::SETTINGS_TAB_AI_PROVIDERS))
                                        .tooltip(text_tooltip(t(keys::TOOLTIP_SETTINGS_TAB_AI)))
                                        .label(t(keys::SETTINGS_TAB_AI_PROVIDERS)),
                                )
                                .on_click(move |ix, _, cx| {
                                    let chosen = *ix;
                                    studio_for_tabs.update(cx, |studio, cx| {
                                        studio.settings_active_tab = chosen;
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(tab_body),
                )
        });
    }

    /// Switches the active project (and top tab bar) to `project_ix` without rebuilding or
    /// collapsing any other expanded projects in the tree view.
    fn focus_project_from_tree(
        &mut self,
        project_ix: usize,
        load_active_doc: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.model.active_project_ix == Some(project_ix) {
            return false;
        }
        self.save_active_chat_draft(cx);
        if self.model.select_project(project_ix).is_none() {
            return false;
        }
        self.restore_active_chat_draft(window, cx);
        if load_active_doc {
            let active_doc = self
                .model
                .projects
                .get(project_ix)
                .and_then(|p| p.active_doc.clone());
            match active_doc {
                Some(ActiveDocument::ProjectSummary) => {
                    self.sync_project_summary_view(true, window, cx);
                }
                Some(ActiveDocument::Source { path, .. }) => {
                    self.load_file_into_editor(&path, window, cx);
                }
                Some(ActiveDocument::Output { target_ix, file_ix }) => {
                    self.load_output_into_editor(target_ix, file_ix, window, cx);
                }
                None => {}
            }
        }
        self.sync_project_summary_view(false, window, cx);
        self.sync_config_editor_readonly(cx);
        self.project_tabs_scroll.scroll_to_item(project_ix);
        self.rebuild_watchers(window, cx);
        if self.model.active_project().is_some_and(|p| {
            p.is_configured && p.report.is_none() && !self.is_project_ai_running(&p.config_path)
        }) {
            self.schedule_compile(project_ix, Duration::from_millis(10), window, cx);
        }
        true
    }

    /// Synchronizes active project focus, tabs, and editor content when the tree selection
    /// changes via keyboard navigation (`Up`/`Down`).
    fn sync_focus_from_tree_selection(
        &mut self,
        node_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.node_meta.get(node_id).cloned() else {
            return;
        };
        match kind {
            TreeNodeKind::WorkspaceRoot { .. } => {}
            TreeNodeKind::ProjectRoot { project_ix } => {
                let is_configured = self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.is_configured);
                let switched = self.focus_project_from_tree(project_ix, !is_configured, window, cx);
                if is_configured {
                    if let Some(proj) = self.model.projects.get_mut(project_ix) {
                        proj.set_active_project_summary();
                    }
                    self.sync_project_summary_view(switched, window, cx);
                }
                self.persist_session(cx);
            }
            TreeNodeKind::ConfigFile { project_ix, path } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.load_file_into_editor(&path, window, cx);
                self.persist_session(cx);
            }
            TreeNodeKind::SourceFile {
                project_ix,
                locale,
                path,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                if let Some(proj) = self.model.active_project_mut() {
                    proj.set_active_source(path.clone(), Some(locale));
                }
                self.load_file_into_editor(&path, window, cx);
                self.persist_session(cx);
            }
            TreeNodeKind::OutputFile {
                project_ix,
                target_ix,
                file_ix,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.load_output_into_editor(target_ix, file_ix, window, cx);
                self.persist_session(cx);
            }
            TreeNodeKind::LocaleFolder { project_ix, .. }
            | TreeNodeKind::OutputRoot { project_ix }
            | TreeNodeKind::OutputGroup { project_ix, .. } => {
                if self.focus_project_from_tree(project_ix, true, window, cx) {
                    self.persist_session(cx);
                }
            }
        }
        cx.notify();
    }

    /// Handles clicking a tree row. Preserves expansion state across all projects so multiple
    /// projects can remain expanded simultaneously, while focusing the clicked item's project
    /// and keeping the top project tabs in sync.
    fn on_tree_item_activated(
        &mut self,
        node_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(kind) = self.node_meta.get(node_id).cloned() else {
            return false;
        };
        let mut stop_propagation = false;
        match kind {
            TreeNodeKind::WorkspaceRoot { .. } => {}
            TreeNodeKind::ProjectRoot { project_ix } => {
                let already_expanded = self.is_tree_node_expanded(node_id, cx);
                let is_configured = self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.is_configured);
                let switched = self.model.active_project_ix != Some(project_ix);
                let already_summary = !switched && self.model.is_viewing_project_summary();
                if switched {
                    self.focus_project_from_tree(project_ix, !is_configured, window, cx);
                }
                if is_configured && let Some(proj) = self.model.projects.get_mut(project_ix) {
                    proj.set_active_project_summary();
                }
                if switched || (is_configured && !already_summary) {
                    if is_configured {
                        self.sync_project_summary_view(switched, window, cx);
                    }
                    if already_expanded {
                        // Keep the project expanded when clicking it to focus / open summary;
                        // a subsequent click on the already-focused summary toggles collapse.
                        self.select_tree_node_without_rebuild(node_id, cx);
                        stop_propagation = true;
                    } else {
                        self.last_observed_tree_selection = Some(node_id.to_string());
                    }
                } else {
                    self.last_observed_tree_selection = Some(node_id.to_string());
                }
                self.persist_session(cx);
            }
            TreeNodeKind::ConfigFile { project_ix, path } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.load_file_into_editor(&path, window, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
                self.persist_session(cx);
            }
            TreeNodeKind::SourceFile {
                project_ix,
                locale,
                path,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                if let Some(proj) = self.model.active_project_mut() {
                    proj.set_active_source(path.clone(), Some(locale));
                }
                self.load_file_into_editor(&path, window, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
                self.persist_session(cx);
            }
            TreeNodeKind::OutputFile {
                project_ix,
                target_ix,
                file_ix,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.load_output_into_editor(target_ix, file_ix, window, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
                self.persist_session(cx);
            }
            TreeNodeKind::LocaleFolder { project_ix, .. }
            | TreeNodeKind::OutputRoot { project_ix }
            | TreeNodeKind::OutputGroup { project_ix, .. } => {
                if self.focus_project_from_tree(project_ix, true, window, cx) {
                    self.persist_session(cx);
                }
                self.last_observed_tree_selection = Some(node_id.to_string());
            }
        }
        cx.notify();
        stop_propagation
    }

    fn open_project_overview(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_configured = self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured);
        if !is_configured {
            return;
        }
        let switched = self.focus_project_from_tree(project_ix, false, window, cx);
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            proj.set_active_project_summary();
        }
        self.sync_project_summary_view(switched, window, cx);
        self.sync_tree_selection_to_active_doc(cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn open_project_config_file(
        &mut self,
        project_ix: usize,
        mode: Option<ConfigEditorMode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(config_path) = self
            .model
            .projects
            .get(project_ix)
            .map(|p| p.config_path.clone())
        else {
            return;
        };
        self.focus_project_from_tree(project_ix, false, window, cx);
        self.load_file_into_editor(&config_path, window, cx);
        if let Some(mode) = mode {
            self.set_config_editor_mode(mode, window, cx);
        }
        self.sync_tree_selection_to_active_doc(cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn set_diagnostics_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_diagnostics = visible;
        self.sync_app_menus(cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn set_ai_chat_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_ai_chat = visible;
        self.sync_app_menus(cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn refresh_ai_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai_providers = detect_available_providers(&self.ai_keystore, process_env);
        self.ai_models_loading = true;
        let providers = self.ai_providers.clone();
        let client = self.ai_client.clone();
        let rt = self.tokio_rt.clone();
        cx.notify();

        self.model_load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let catalog: Vec<ProviderModels> = cx
                .background_spawn(
                    async move { rt.block_on(load_model_catalog(&client, &providers)) },
                )
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.apply_model_catalog(catalog, window, cx);
            });
        }));
    }

    fn apply_model_catalog(
        &mut self,
        catalog: Vec<ProviderModels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ai_models_loading = false;
        let mut groups = Vec::with_capacity(catalog.len());
        let mut available_specs: Vec<String> = Vec::new();

        for group in catalog {
            let group_title = match group.provider.key_env {
                Some(env_name) => {
                    let src = self.ai_keystore.key_source(env_name, process_env);
                    let src_tag = match src {
                        KeySource::Keyring => t(keys::SETTINGS_AI_SOURCE_KEYRING),
                        KeySource::Env => t(keys::SETTINGS_AI_SOURCE_ENV),
                        KeySource::None => env_name.to_string(),
                    };
                    format!("{} ({src_tag})", group.provider.label)
                }
                None => group.provider.label.clone(),
            };

            let items: Vec<ModelOption> = if let Some(err) = group.error {
                vec![ModelOption {
                    provider_label: SharedString::from(group.provider.label),
                    model: SharedString::from(tf(
                        keys::AI_CHAT_MODELS_ERROR,
                        &[("error", err.into())],
                    )),
                    spec: SharedString::new_static(""),
                    disabled: true,
                }]
            } else if group.models.is_empty() {
                vec![ModelOption {
                    provider_label: SharedString::from(group.provider.label),
                    model: SharedString::from(t(keys::AI_CHAT_MODELS_EMPTY)),
                    spec: SharedString::new_static(""),
                    disabled: true,
                }]
            } else {
                group
                    .models
                    .into_iter()
                    .map(|choice| {
                        available_specs.push(choice.spec.clone());
                        ModelOption {
                            provider_label: SharedString::from(choice.provider_label),
                            model: SharedString::from(choice.model),
                            spec: SharedString::from(choice.spec),
                            disabled: false,
                        }
                    })
                    .collect()
            };

            groups.push(SelectGroup::new(group_title).items(items));
        }

        self.ai_has_models = !available_specs.is_empty();

        // Preserve saved/selected model if still available; otherwise pick the first valid model.
        let chosen = self
            .selected_model
            .as_ref()
            .filter(|s| available_specs.iter().any(|a| a == *s))
            .cloned()
            .or_else(|| available_specs.first().cloned());

        self.selected_model = chosen.clone();
        self.model_select.update(cx, |select, cx| {
            select.set_items(ModelSelectDelegate::new(groups), window, cx);
            if let Some(ref spec) = chosen {
                select.set_selected_value(&SharedString::from(spec.clone()), window, cx);
            } else {
                select.set_selected_index(None, window, cx);
            }
        });

        if self.settings.ai_model != chosen {
            self.settings.ai_model = chosen;
            let _ = self.settings.save();
        }
        cx.notify();
    }

    fn on_model_select_event(
        &mut self,
        _state: &Entity<SelectState<ModelSelectDelegate>>,
        event: &SelectEvent<ModelSelectDelegate>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let SelectEvent::Confirm(Some(spec)) = event {
            if spec.is_empty() {
                return;
            }
            self.selected_model = Some(spec.to_string());
            self.settings.ai_model = Some(spec.to_string());
            if let Err(err) = self.settings.save() {
                warn!(error = %err, "failed to save selected AI model");
            }
            cx.notify();
        }
    }

    fn on_chat_input_event(
        &mut self,
        state: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let next_draft = state.read(cx).value().to_string();
                let key = self.active_project_key();
                let session = self.ai_session_mut(key.as_deref());
                if session.draft_input != next_draft {
                    session.draft_input = next_draft;
                    self.schedule_session_save(window, cx);
                }
            }
            InputEvent::PressEnter { shift: false, .. } => {
                self.submit_chat_input(window, cx);
            }
            _ => {}
        }
    }

    fn submit_chat_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.active_project().is_none()
            || self.active_ai_session().streaming
            || !self.ai_has_models
        {
            return;
        }
        let raw = self.chat_input.read(cx).value().to_string();
        let prompt = raw.trim().to_string();
        if prompt.is_empty() {
            return;
        }
        self.chat_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        let key = self.active_project_key();
        self.ai_session_mut(key.as_deref()).draft_input.clear();
        self.persist_session(cx);
        self.start_ai_turn(prompt, window, cx);
    }

    fn build_active_project_context(&self) -> (Option<ProjectContext>, Option<ProjectHandle>) {
        let Some(proj) = self.model.active_project() else {
            return (None, None);
        };
        if !proj.is_configured {
            return (None, None);
        }
        let active_file = self
            .model
            .active_file()
            .and_then(|p| p.strip_prefix(&proj.root_dir).ok())
            .map(|p| p.to_string_lossy().replace('\\', "/"));
        let active_locale = self.model.active_file_locale().map(str::to_owned);
        let ctx = ProjectContext {
            project_name: proj.config.project.name.clone(),
            source_format: proj.config.project.source_format,
            source_locale: proj.config.project.source_locale.clone(),
            locales: proj.config.project.locales.clone(),
            source_dir: proj
                .config
                .project
                .source_dir
                .to_string_lossy()
                .into_owned(),
            targets: proj
                .config
                .targets
                .iter()
                .map(|t| (t.id.clone(), t.format))
                .collect(),
            active_file,
            active_locale,
        };
        let handle = ProjectHandle::new(
            proj.root_dir.clone(),
            proj.config_path.clone(),
            proj.config.project.source_format,
        );
        (Some(ctx), Some(handle))
    }

    fn start_ai_turn(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.active_project().is_none() {
            return;
        }
        let Some(model_spec) = self.selected_model.clone() else {
            return;
        };
        let target_key = self.active_project_key();
        if self
            .ai_session_for(target_key.as_deref())
            .is_some_and(|s| s.streaming)
        {
            return;
        }

        // Cancel any pending auto-compile for the targeted project so build outputs never race.
        if let Some(ref key) = target_key {
            self.compile_tasks.remove(key);
        }

        let (project_ctx, project_handle) = self.build_active_project_context();
        let system = system_prompt(project_ctx.as_ref());
        let provider_label = SharedString::from(
            provider_label_from_spec(&model_spec).unwrap_or_else(|| model_spec.clone()),
        );

        let history_snapshot = {
            let session = self.ai_session_mut(target_key.as_deref());
            session.entries.push(ChatEntry::User {
                content: prompt.clone(),
            });
            session.history.push(genai::chat::ChatMessage::user(prompt));
            session.streaming = true;
            session.dirty_uncompiled = false;
            session.history.clone()
        };

        let (tx, mut rx) = mpsc::unbounded_channel::<TurnChannelMsg>();
        let client = self.ai_client.clone();
        let model_for_task = model_spec.clone();
        let tokio_handle = self.tokio_rt.spawn(async move {
            let mut history = history_snapshot;
            let tx_events = tx.clone();
            run_turn(
                &client,
                &model_for_task,
                system,
                &mut history,
                project_handle,
                move |event| {
                    let _ = tx_events.send(TurnChannelMsg::Event(event));
                },
            )
            .await;
            let _ = tx.send(TurnChannelMsg::History(history));
        });
        let abort_guard = AbortOnDrop(tokio_handle.abort_handle());

        let key_for_loop = target_key.clone();
        let ui_task = cx.spawn_in(window, async move |this, cx| {
            let _abort_guard = abort_guard;
            while let Some(msg) = rx.recv().await {
                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.handle_ai_turn_msg(
                        key_for_loop.as_deref(),
                        &provider_label,
                        msg,
                        window,
                        cx,
                    );
                });
            }
            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_ai_session(key_for_loop.as_deref(), false, window, cx);
            });
        });

        self.ai_session_mut(target_key.as_deref()).task = Some(ui_task);
        self.sync_config_editor_readonly(cx);
        cx.notify();
    }

    fn handle_ai_turn_msg(
        &mut self,
        target_key: Option<&Path>,
        provider_label: &SharedString,
        msg: TurnChannelMsg,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut pending_effect: Option<ToolUiEffect> = None;

        {
            let session = self.ai_session_mut(target_key);
            match msg {
                TurnChannelMsg::History(history) => {
                    session.history = history;
                }
                TurnChannelMsg::Event(AgentEvent::StreamStarted) => {
                    let needs_new = !matches!(
                        session.entries.last(),
                        Some(ChatEntry::Assistant {
                            streaming: true,
                            content,
                            ..
                        }) if content.is_empty()
                    );
                    if needs_new {
                        session.entries.push(ChatEntry::Assistant {
                            provider_label: provider_label.clone(),
                            content: String::new(),
                            streaming: true,
                            stopped: false,
                        });
                    }
                }
                TurnChannelMsg::Event(AgentEvent::TextDelta(delta)) => {
                    if let Some(ChatEntry::Assistant {
                        content,
                        streaming: true,
                        ..
                    }) = session.entries.last_mut()
                    {
                        content.push_str(&delta);
                    } else {
                        session.entries.push(ChatEntry::Assistant {
                            provider_label: provider_label.clone(),
                            content: delta,
                            streaming: true,
                            stopped: false,
                        });
                    }
                }
                TurnChannelMsg::Event(AgentEvent::ToolCallDetected { call_id, name }) => {
                    session.finish_open_assistant_stream(false);
                    let exists = session.entries.iter().any(
                        |e| matches!(e, ChatEntry::ToolCall { call_id: id, .. } if id == &call_id),
                    );
                    if !exists {
                        let summary = tf(
                            keys::AI_CHAT_TOOL_PREPARING,
                            &[("tool", name.as_str().into())],
                        );
                        session.entries.push(ChatEntry::ToolCall {
                            call_id,
                            name,
                            summary,
                            status: ToolCallStatus::Preparing,
                            detail: None,
                        });
                    }
                }
                TurnChannelMsg::Event(AgentEvent::ToolStarted {
                    call_id,
                    name,
                    summary,
                }) => {
                    session.finish_open_assistant_stream(false);
                    if let Some(ChatEntry::ToolCall {
                        summary: s, status, ..
                    }) = session.entries.iter_mut().rev().find(
                        |e| matches!(e, ChatEntry::ToolCall { call_id: id, .. } if id == &call_id),
                    ) {
                        *s = summary;
                        *status = ToolCallStatus::Running;
                    } else {
                        session.entries.push(ChatEntry::ToolCall {
                            call_id,
                            name,
                            summary,
                            status: ToolCallStatus::Running,
                            detail: None,
                        });
                    }
                }
                TurnChannelMsg::Event(AgentEvent::ToolFinished {
                    call_id,
                    name,
                    summary,
                    ok,
                    detail,
                    ui_effect,
                }) => {
                    if let Some(ChatEntry::ToolCall {
                        summary: s,
                        status,
                        detail: d,
                        ..
                    }) = session.entries.iter_mut().rev().find(
                        |e| matches!(e, ChatEntry::ToolCall { call_id: id, .. } if id == &call_id),
                    ) {
                        *s = summary;
                        *status = if ok {
                            ToolCallStatus::Done
                        } else {
                            ToolCallStatus::Error
                        };
                        *d = detail;
                    } else {
                        session.entries.push(ChatEntry::ToolCall {
                            call_id,
                            name,
                            summary,
                            status: if ok {
                                ToolCallStatus::Done
                            } else {
                                ToolCallStatus::Error
                            },
                            detail,
                        });
                    }
                    match &ui_effect {
                        Some(ToolUiEffect::ProjectFilesChanged { .. }) => {
                            session.dirty_uncompiled = true;
                        }
                        Some(ToolUiEffect::CompileFinished { .. }) => {
                            session.dirty_uncompiled = false;
                        }
                        None => {}
                    }
                    pending_effect = ui_effect;
                }
                TurnChannelMsg::Event(AgentEvent::RoundLimitReached) => {
                    session.finish_open_assistant_stream(false);
                    session.entries.push(ChatEntry::Notice {
                        is_error: false,
                        content: t(keys::AI_CHAT_ROUND_LIMIT),
                    });
                }
                TurnChannelMsg::Event(AgentEvent::Failed(err)) => {
                    session.finish_open_assistant_stream(false);
                    session.entries.push(ChatEntry::Notice {
                        is_error: true,
                        content: tf(keys::AI_CHAT_ERROR, &[("error", err.into())]),
                    });
                }
                TurnChannelMsg::Event(AgentEvent::TurnFinished) => {
                    session.finish_open_assistant_stream(false);
                }
            }
        }

        // Apply deterministic project synchronization for the targeted project (even if another tab is active).
        if let (Some(key), Some(effect)) = (target_key, pending_effect)
            && let Some(proj_ix) = self.project_index_by_key(key)
        {
            match effect {
                ToolUiEffect::ProjectFilesChanged { modified_path } => {
                    let _ = self.model.reload_project(proj_ix);
                    self.refresh_tree(cx);
                    if self.model.active_project_ix == Some(proj_ix)
                        && !self.model.is_viewing_output()
                        && let Some(mod_path) = modified_path
                        && self.model.active_file().is_some_and(|active| {
                            active == &mod_path
                                || canonical_config_key(active) == canonical_config_key(&mod_path)
                        })
                    {
                        self.load_file_into_editor(&mod_path, window, cx);
                    }
                }
                ToolUiEffect::CompileFinished { config, report } => {
                    self.model.apply_compile_result(proj_ix, *config, *report);
                    self.refresh_tree(cx);
                    if self.model.active_project_ix == Some(proj_ix) {
                        self.sync_project_summary_view(false, window, cx);
                        if self.model.is_viewing_output() {
                            self.sync_active_output_editor(window, cx);
                        }
                    }
                }
            }
        }

        cx.notify();
    }

    fn stop_active_ai_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.active_project_key();
        self.finish_ai_session(key.as_deref(), true, window, cx);
    }

    fn finish_ai_session(
        &mut self,
        target_key: Option<&Path>,
        stopped_by_user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let needs_reconcile_compile = {
            let Some(session) = (match target_key {
                Some(k) => self.ai_sessions.get_mut(k),
                None => Some(&mut self.no_project_ai_session),
            }) else {
                return;
            };
            if !session.streaming && session.task.is_none() {
                return;
            }
            session.finish_open_assistant_stream(stopped_by_user);
            if stopped_by_user {
                // Mark any still-running tool row as aborted cleanly.
                for entry in &mut session.entries {
                    if let ChatEntry::ToolCall { status, detail, .. } = entry
                        && matches!(status, ToolCallStatus::Preparing | ToolCallStatus::Running)
                    {
                        *status = ToolCallStatus::Error;
                        *detail = Some(t(keys::AI_CHAT_STOPPED_NOTE));
                    }
                }
                session.entries.push(ChatEntry::Notice {
                    is_error: false,
                    content: t(keys::AI_CHAT_STOPPED_NOTE),
                });
            }
            session.streaming = false;
            session.task = None;
            session.watch_mute_until =
                Some(Instant::now() + Duration::from_millis(AI_WATCH_GRACE_MS));
            let dirty = session.dirty_uncompiled;
            session.dirty_uncompiled = false;
            dirty
        };

        // Rebuild watchers so newly created locale directories are watched once unlocked.
        self.rebuild_watchers(window, cx);
        self.sync_config_editor_readonly(cx);

        // If files were modified without a subsequent compile_project (e.g. user clicked Stop),
        // schedule one clean compile for that project to reconcile diagnostics and outputs.
        if needs_reconcile_compile
            && let Some(key) = target_key
            && let Some(proj_ix) = self.project_index_by_key(key)
        {
            self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
        }

        cx.notify();
    }

    fn clear_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.active_project_key();
        if self
            .ai_session_for(key.as_deref())
            .is_some_and(|s| s.streaming)
        {
            self.finish_ai_session(key.as_deref(), true, window, cx);
        }
        let session = self.ai_session_mut(key.as_deref());
        session.entries = vec![ChatEntry::Welcome];
        session.history.clear();
        cx.notify();
    }

    fn panel_close_button(
        &self,
        id: &'static str,
        accessibility_id: &'static str,
        tooltip_text: String,
        on_close: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Button::new(id)
            .accessibility_id(accessibility_id)
            .accessibility_label(tooltip_text.clone())
            .tooltip(tooltip_text)
            .xsmall()
            .ghost()
            .icon(IconName::X)
            .on_click(cx.listener(move |this, _, _, cx| on_close(this, cx)))
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (status_icon, status_tag) = self.build_status_badge(cx);
        let status_label = self.model.status().label();
        let status_tip = tf(
            keys::TOOLTIP_TOOLBAR_BUILD_STATUS,
            &[("status", status_label.as_str().into())],
        );
        let is_ai_locked = self.is_active_project_ai_locked();

        TitleBar::new().w_full().overflow_hidden().child(
            h_flex()
                .flex_1()
                .w_full()
                .min_w_0()
                .h_full()
                .self_stretch()
                .items_stretch()
                .justify_between()
                .overflow_hidden()
                .pr_3()
                .child(self.render_project_tabs(cx))
                .child(
                    h_flex()
                        .flex_none()
                        .h_full()
                        .items_center()
                        .gap_1p5()
                        .pl_2()
                        .when(is_ai_locked, |row| {
                            row.child(
                                h_flex()
                                    .id("toolbar-ai-editing")
                                    .accessibility_id("toolbar.ai-editing")
                                    .aria_label(t(keys::TOOLTIP_TOOLBAR_AI_EDITING))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_TOOLBAR_AI_EDITING)))
                                    .items_center()
                                    .gap_1()
                                    .child(Spinner::new().xsmall().color(cx.theme().primary))
                                    .child(
                                        Tag::primary()
                                            .small()
                                            .outline()
                                            .child(t(keys::STATUS_AI_EDITING)),
                                    ),
                            )
                        })
                        .child(
                            h_flex()
                                .id("toolbar-build-status")
                                .accessibility_id("toolbar.build-status")
                                .aria_label(status_tip.clone())
                                .tooltip(text_tooltip(status_tip))
                                .items_center()
                                .gap_1p5()
                                .child(status_icon)
                                .child(status_tag),
                        ),
                ),
        )
    }

    fn render_project_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_ix = self.model.active_project_ix;
        let has_projects = !self.model.projects.is_empty();
        let tab_scroll = self.project_tabs_scroll.clone();
        let scroll_for_prepaint = self.project_tabs_scroll.clone();
        let scroll_for_menu = self.project_tabs_scroll.clone();
        let view_for_prepaint = cx.entity().downgrade();
        let view_for_menu = cx.entity().clone();
        let show_overflow_btn = has_projects
            && (self.project_tabs_overflow || self.project_tabs_scroll.max_offset().x > px(1.));

        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_stretch()
            .overflow_hidden()
            .when(has_projects, |bar| {
                bar.border_l_1().border_color(cx.theme().border)
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_hidden()
                    .on_prepaint(move |_bounds, window, cx| {
                        let overflows = scroll_for_prepaint.max_offset().x > px(1.);
                        let weak = view_for_prepaint.clone();
                        if let Some(entity) = weak.upgrade()
                            && entity.read(cx).project_tabs_overflow != overflows
                        {
                            window.defer(cx, move |_, cx| {
                                _ = weak.update(cx, |studio, cx| {
                                    if studio.project_tabs_overflow != overflows {
                                        studio.project_tabs_overflow = overflows;
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    })
                    .child(
                        h_flex()
                            .id("open-projects-tab-bar")
                            .absolute()
                            .inset_0()
                            .items_stretch()
                            .overflow_x_scroll()
                            .lock_scroll_axis()
                            .track_scroll(&tab_scroll)
                            .children(self.model.projects.iter().enumerate().map(|(ix, proj)| {
                                let is_active = active_ix == Some(ix);
                                let is_ai_running = self.is_project_ai_running(&proj.config_path);
                                let status_icon = status_icon_for(proj.status, cx);
                                let tab_bg = if is_active {
                                    cx.theme().tab_active
                                } else {
                                    cx.theme().transparent
                                };
                                let tab_fg = if is_active {
                                    cx.theme().tab_active_foreground
                                } else {
                                    cx.theme().tab_foreground
                                };
                                let tab_path = abbreviate_home(&proj.root_dir);
                                let tab_tip = tf(
                                    keys::TOOLTIP_TOOLBAR_PROJECT_TAB,
                                    &[
                                        ("name", proj.config.project.name.as_str().into()),
                                        ("path", tab_path.as_str().into()),
                                    ],
                                );
                                let close_tip = tf(
                                    keys::TOOLTIP_TOOLBAR_CLOSE_PROJECT,
                                    &[("name", proj.config.project.name.as_str().into())],
                                );

                                h_flex()
                                    .id(("project-tab", ix))
                                    .accessibility_id(format!("toolbar.project-tab.{ix}"))
                                    .aria_label(tab_tip.clone())
                                    .tooltip(text_tooltip(tab_tip))
                                    .flex_shrink_0()
                                    .h_full()
                                    .items_center()
                                    .gap_1p5()
                                    .px_2p5()
                                    .bg(tab_bg)
                                    .text_color(tab_fg)
                                    .border_r_1()
                                    .border_color(cx.theme().border)
                                    .cursor_pointer()
                                    .when(!is_active, |tab| {
                                        tab.hover(|s| {
                                            s.bg(cx.theme().secondary_hover)
                                                .text_color(cx.theme().tab_active_foreground)
                                        })
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.switch_project_tab(ix, window, cx);
                                    }))
                                    .child(if is_ai_running {
                                        Spinner::new()
                                            .xsmall()
                                            .color(cx.theme().primary)
                                            .into_any_element()
                                    } else {
                                        status_icon.into_any_element()
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .whitespace_nowrap()
                                            .when(is_active, |d| d.font_medium())
                                            .child(
                                                if proj.config.project.source_locale.is_empty() {
                                                    proj.config.project.name.clone()
                                                } else {
                                                    tf(
                                                        keys::TAB_PROJECT_LABEL,
                                                        &[
                                                            (
                                                                "name",
                                                                proj.config
                                                                    .project
                                                                    .name
                                                                    .as_str()
                                                                    .into(),
                                                            ),
                                                            (
                                                                "locale",
                                                                proj.config
                                                                    .project
                                                                    .source_locale
                                                                    .as_str()
                                                                    .into(),
                                                            ),
                                                        ],
                                                    )
                                                },
                                            ),
                                    )
                                    .when(is_ai_running, |tab| {
                                        tab.child(
                                            Icon::new(IconName::Bot)
                                                .size_3()
                                                .text_color(cx.theme().primary),
                                        )
                                    })
                                    .child(
                                        Button::new(("close-proj-tab", ix))
                                            .accessibility_id(format!(
                                                "toolbar.project-tab.{ix}.close"
                                            ))
                                            .accessibility_label(close_tip.clone())
                                            .tooltip(close_tip)
                                            .xsmall()
                                            .ghost()
                                            .icon(IconName::X)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.close_project_tab(ix, window, cx);
                                            })),
                                    )
                            })),
                    )
                    .child(ScrollableMask::vertical_wheel(&self.project_tabs_scroll)),
            )
            .when(show_overflow_btn, |bar| {
                bar.child(
                    h_flex()
                        .flex_none()
                        .h_full()
                        .items_center()
                        .px_1()
                        .border_l_1()
                        .border_r_1()
                        .border_color(cx.theme().border)
                        .child(
                            Button::new("overflow-project-tabs-btn")
                                .accessibility_id("toolbar.overflow-projects")
                                .accessibility_label(t(keys::TOOLTIP_TOOLBAR_OVERFLOW_PROJECTS))
                                .tooltip(t(keys::TOOLTIP_TOOLBAR_OVERFLOW_PROJECTS))
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronRight)
                                .dropdown_menu(move |mut menu, _window, cx| {
                                    menu = menu.scrollable(true);
                                    let viewport = scroll_for_menu.bounds();
                                    let (active, all_items): (
                                        Option<usize>,
                                        Vec<(usize, String, bool)>,
                                    ) = {
                                        let studio = view_for_menu.read(cx);
                                        let items = studio
                                            .model
                                            .projects
                                            .iter()
                                            .enumerate()
                                            .map(|(ix, proj)| {
                                                let label =
                                                    if proj.config.project.source_locale.is_empty()
                                                    {
                                                        proj.config.project.name.clone()
                                                    } else {
                                                        tf(
                                                            keys::TAB_PROJECT_LABEL,
                                                            &[
                                                                (
                                                                    "name",
                                                                    proj.config
                                                                        .project
                                                                        .name
                                                                        .as_str()
                                                                        .into(),
                                                                ),
                                                                (
                                                                    "locale",
                                                                    proj.config
                                                                        .project
                                                                        .source_locale
                                                                        .as_str()
                                                                        .into(),
                                                                ),
                                                            ],
                                                        )
                                                    };
                                                let is_hidden =
                                                    match scroll_for_menu.bounds_for_item(ix) {
                                                        Some(item_bounds)
                                                            if viewport.size.width > px(0.) =>
                                                        {
                                                            item_bounds.left()
                                                                < viewport.left() + px(1.)
                                                                || item_bounds.right()
                                                                    > viewport.right() - px(1.)
                                                        }
                                                        _ => true,
                                                    };
                                                (ix, label, is_hidden)
                                            })
                                            .collect();
                                        (studio.model.active_project_ix, items)
                                    };

                                    let has_hidden = all_items.iter().any(|(_, _, hidden)| *hidden);
                                    for (ix, label, hidden) in all_items {
                                        if has_hidden && !hidden {
                                            continue;
                                        }
                                        let view_click = view_for_menu.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(label)
                                                .checked(active == Some(ix))
                                                .on_click(move |_, window, cx| {
                                                    view_click.update(cx, |studio, cx| {
                                                        studio.switch_project_tab(ix, window, cx);
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                })
                                .anchor(Anchor::TopRight),
                        ),
                )
            })
    }

    fn build_status_badge(&self, cx: &App) -> (Icon, Tag) {
        let status = self.model.status();
        let label = status.label();
        match status {
            CompileStatus::NoProject => (
                status_icon_for(status, cx),
                Tag::secondary().small().child(label),
            ),
            CompileStatus::NeedsSetup => (
                status_icon_for(status, cx),
                Tag::info().small().outline().child(label),
            ),
            CompileStatus::UpToDate => (
                status_icon_for(status, cx),
                Tag::success().small().outline().child(label),
            ),
            CompileStatus::Dirty => (
                status_icon_for(status, cx),
                Tag::info().small().outline().child(label),
            ),
            CompileStatus::Compiling => (
                status_icon_for(status, cx),
                Tag::primary().small().outline().child(label),
            ),
            CompileStatus::Warnings(_) => (
                status_icon_for(status, cx),
                Tag::warning().small().outline().child(label),
            ),
            CompileStatus::Errors(_) => (
                status_icon_for(status, cx),
                Tag::danger().small().outline().child(label),
            ),
        }
    }

    fn render_left_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().clone();
        let view_ctx = cx.entity().clone();
        let ai_locked_projects: HashSet<usize> = self
            .model
            .projects
            .iter()
            .enumerate()
            .filter_map(|(ix, p)| self.is_project_ai_running(&p.config_path).then_some(ix))
            .collect();
        let enabled_formats_by_project: Vec<HashSet<TargetFormat>> = self
            .model
            .projects
            .iter()
            .map(|p| p.draft.targets.iter().map(|t| t.format).collect())
            .collect();
        let configured_locales_by_project: Vec<(bool, HashSet<String>)> = self
            .model
            .projects
            .iter()
            .map(|p| {
                let mut used: HashSet<String> = p
                    .draft
                    .project
                    .locales
                    .iter()
                    .map(|l| l.to_ascii_lowercase())
                    .collect();
                if let Some(src) = &p.draft.project.source_locale {
                    used.insert(src.to_ascii_lowercase());
                }
                (p.is_configured, used)
            })
            .collect();
        let tree_locale_search = self.tree_locale_search.clone();
        let open_locale_popover_project = self.tree_locale_popover_project;
        let watcher_paused = self
            .model
            .active_project()
            .is_some_and(|p| self.is_project_watch_muted(&p.config_path));

        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .when(watcher_paused, |col| {
                col.child(
                    h_flex()
                        .px_2p5()
                        .py_1()
                        .border_b_1()
                        .border_color(cx.theme().warning.opacity(0.35))
                        .bg(cx.theme().warning.opacity(0.08))
                        .items_center()
                        .justify_between()
                        .gap_1p5()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Icon::new(IconName::Lock)
                                        .size_3()
                                        .text_color(cx.theme().warning),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().warning)
                                        .child(t(keys::STATUS_WATCHER_PAUSED)),
                                ),
                        )
                        .child(Spinner::new().xsmall().color(cx.theme().warning)),
                )
            })
            .child(if self.model.projects.is_empty() {
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::TREE_NO_PROJECT)),
                    )
                    .into_any_element()
            } else {
                div()
                    .id("sidebar-tree-wrap")
                    .accessibility_id("sidebar.tree")
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .p_1()
                    .child(
                        tree(&self.tree_state, move |ix, entry, selected, _, cx| {
                            let item_id = entry.item().id.to_string();
                            let item_label = entry.item().label.to_string();
                            let kind = view.read(cx).node_meta.get(&item_id).cloned();
                            let kind = kind.as_ref();
                            let is_workspace_root =
                                matches!(kind, Some(TreeNodeKind::WorkspaceRoot { .. }));
                            let row_a11y_label = match kind {
                                Some(TreeNodeKind::WorkspaceRoot { .. }) => tf(
                                    keys::TOOLTIP_TREE_WORKSPACE,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::ProjectRoot { .. }) => tf(
                                    keys::TOOLTIP_TREE_PROJECT,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::ConfigFile { .. }) => t(keys::TOOLTIP_TREE_CONFIG),
                                Some(TreeNodeKind::LocaleFolder { locale, .. }) => tf(
                                    keys::TOOLTIP_TREE_LOCALE,
                                    &[("locale", locale.as_str().into())],
                                ),
                                Some(TreeNodeKind::SourceFile { .. }) => tf(
                                    keys::TOOLTIP_TREE_SOURCE_FILE,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::OutputRoot { .. }) => {
                                    t(keys::TOOLTIP_TREE_OUTPUT_ROOT)
                                }
                                Some(TreeNodeKind::OutputGroup { .. }) => tf(
                                    keys::TOOLTIP_TREE_OUTPUT_GROUP,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::OutputFile { .. }) => tf(
                                    keys::TOOLTIP_TREE_OUTPUT_FILE,
                                    &[("name", item_label.as_str().into())],
                                ),
                                None => item_label.clone(),
                            };
                            let icon = match kind {
                                Some(TreeNodeKind::WorkspaceRoot { .. }) => IconName::Boxes,
                                Some(TreeNodeKind::ProjectRoot { .. }) => IconName::Languages,
                                Some(TreeNodeKind::ConfigFile { .. }) => IconName::FileCog,
                                Some(
                                    TreeNodeKind::LocaleFolder { .. }
                                    | TreeNodeKind::OutputRoot { .. }
                                    | TreeNodeKind::OutputGroup { .. },
                                ) => {
                                    if entry.is_expanded() {
                                        IconName::FolderOpen
                                    } else {
                                        IconName::Folder
                                    }
                                }
                                Some(
                                    TreeNodeKind::SourceFile { .. }
                                    | TreeNodeKind::OutputFile { .. },
                                )
                                | None => IconName::FileCode,
                            };
                            let project_add_locale = match kind {
                                Some(TreeNodeKind::ProjectRoot { project_ix }) => Some(*project_ix),
                                _ => None,
                            };
                            let locale_add_target = match kind {
                                Some(TreeNodeKind::LocaleFolder { project_ix, locale }) => {
                                    Some((*project_ix, locale.clone()))
                                }
                                _ => None,
                            };
                            let output_add_project = match kind {
                                Some(TreeNodeKind::OutputRoot { project_ix }) => Some(*project_ix),
                                _ => None,
                            };
                            let indent = px((entry.depth() as f32) * 14.0 + 6.0);
                            let row_group = SharedString::from(format!("tree-row-{ix}"));
                            let view_handle = view.clone();
                            let view_for_locale_menu = view.clone();
                            let view_for_add = view.clone();
                            let view_for_output = view.clone();
                            let locale_search_entity = tree_locale_search.clone();
                            let clicked_id = item_id.clone();

                            ListItem::new(ix)
                                .accessibility_id(format!("sidebar.tree.item.{item_id}"))
                                .accessibility_label(row_a11y_label)
                                .group(row_group.clone())
                                .h(px(26.))
                                .pl(indent)
                                .pr_1p5()
                                .selected(selected)
                                .on_click(move |_, window, cx| {
                                    let stop = view_handle.update(cx, |studio, cx| {
                                        studio.on_tree_item_activated(&clicked_id, window, cx)
                                    });
                                    if stop {
                                        cx.stop_propagation();
                                    }
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            h_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    Icon::new(icon).size_3p5().text_color(
                                                        if is_workspace_root {
                                                            cx.theme().primary
                                                        } else {
                                                            cx.theme().muted_foreground
                                                        },
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .when(is_workspace_root, |d| {
                                                            d.font_semibold()
                                                        })
                                                        .truncate()
                                                        .child(entry.item().label.clone()),
                                                ),
                                        )
                                        .when_some(project_add_locale, |row, proj_ix| {
                                            let locked = ai_locked_projects.contains(&proj_ix);
                                            let (configured, has_available) =
                                                configured_locales_by_project
                                                    .get(proj_ix)
                                                    .map(|(cfg, used)| {
                                                        (
                                                            *cfg,
                                                            SUPPORTED_LOCALES.iter().any(|loc| {
                                                                !used.contains(
                                                                    &loc.tag.to_ascii_lowercase(),
                                                                )
                                                            }),
                                                        )
                                                    })
                                                    .unwrap_or((false, false));
                                            let disabled = locked || !configured || !has_available;
                                            let is_popover_open =
                                                open_locale_popover_project == Some(proj_ix);
                                            let hover_group = row_group.clone();

                                            row.child(
                                                div()
                                                    .id(("project-add-locale-wrap", ix))
                                                    .when(!is_popover_open, |d| {
                                                        d.opacity(0.).group_hover(
                                                            hover_group,
                                                            |s| s.opacity(1.),
                                                        )
                                                    })
                                                    .on_click(|_, _, cx| cx.stop_propagation())
                                                    .child(if disabled {
                                                        Button::new(("project-add-locale-btn", ix))
                                                            .accessibility_id(format!(
                                                                "sidebar.project.{proj_ix}.add-locale"
                                                            ))
                                                            .accessibility_label(t(
                                                                keys::TOOLTIP_TREE_ADD_LOCALE,
                                                            ))
                                                            .xsmall()
                                                            .ghost()
                                                            .disabled(true)
                                                            .icon(IconName::Plus)
                                                            .tooltip(t(
                                                                keys::TOOLTIP_TREE_ADD_LOCALE,
                                                            ))
                                                            .into_any_element()
                                                    } else {
                                                        let view_for_open =
                                                            view_for_locale_menu.clone();
                                                        let view_for_content =
                                                            view_for_locale_menu.clone();
                                                        let search_for_open =
                                                            locale_search_entity.clone();
                                                        let search_for_content =
                                                            locale_search_entity.clone();
                                                        let search_focus =
                                                            locale_search_entity.focus_handle(cx);

                                                        Popover::new((
                                                            "project-add-locale-popover",
                                                            ix,
                                                        ))
                                                        .track_focus(&search_focus)
                                                        .w(px(280.))
                                                        .p_1p5()
                                                        .trigger(
                                                            Button::new((
                                                                "project-add-locale-btn",
                                                                ix,
                                                            ))
                                                            .accessibility_id(format!(
                                                                "sidebar.project.{proj_ix}.add-locale"
                                                            ))
                                                            .accessibility_label(t(
                                                                keys::TOOLTIP_TREE_ADD_LOCALE,
                                                            ))
                                                            .xsmall()
                                                            .ghost()
                                                            .icon(IconName::Plus)
                                                            .tooltip(t(
                                                                keys::TOOLTIP_TREE_ADD_LOCALE,
                                                            )),
                                                        )
                                                        .on_open_change(move |open, window, cx| {
                                                            let is_open = *open;
                                                            search_for_open.update(
                                                                cx,
                                                                |input, cx| {
                                                                    input.set_value("", window, cx);
                                                                    if is_open {
                                                                        input.focus(window, cx);
                                                                    }
                                                                },
                                                            );
                                                            if is_open {
                                                                // Re-focus once the popover content
                                                                // mounts the search Input into the
                                                                // rendered frame so keyboard input
                                                                // always targets the menu.
                                                                let search_defer =
                                                                    search_for_open.clone();
                                                                window.defer(cx, move |window, cx| {
                                                                    search_defer.update(
                                                                        cx,
                                                                        |input, cx| {
                                                                            input.focus(window, cx);
                                                                        },
                                                                    );
                                                                });
                                                            }
                                                            view_for_open.update(cx, |studio, cx| {
                                                                studio.tree_locale_popover_project =
                                                                    is_open.then_some(proj_ix);
                                                                studio.tree_locale_selected_ix = 0;
                                                                studio
                                                                    .tree_locale_scroll
                                                                    .scroll_to_item(0);
                                                                cx.notify();
                                                            });
                                                        })
                                                        .content(move |_, _window, cx| {
                                                            let popover_entity = cx.entity();
                                                            let raw_query = search_for_content
                                                                .read(cx)
                                                                .value()
                                                                .to_string();
                                                            let has_query = !raw_query.is_empty();

                                                            let (matches, selected_ix, scroll_handle) = {
                                                                let studio =
                                                                    view_for_content.read(cx);
                                                                let list = studio
                                                                    .filtered_available_locales(
                                                                        proj_ix, &raw_query,
                                                                    );
                                                                let sel = if list.is_empty() {
                                                                    0
                                                                } else {
                                                                    studio
                                                                        .tree_locale_selected_ix
                                                                        .min(list.len() - 1)
                                                                };
                                                                (
                                                                    list,
                                                                    sel,
                                                                    studio.tree_locale_scroll.clone(),
                                                                )
                                                            };

                                                            let search_for_clear =
                                                                search_for_content.clone();
                                                            let search_for_focus =
                                                                search_for_content.clone();

                                                            v_flex()
                                                                .w_full()
                                                                .gap_1p5()
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    move |_, window, cx| {
                                                                        search_for_focus.update(
                                                                            cx,
                                                                            |input, cx| {
                                                                                input.focus(
                                                                                    window, cx,
                                                                                );
                                                                            },
                                                                        );
                                                                        window.prevent_default();
                                                                    },
                                                                )
                                                                .capture_action({
                                                                    let view =
                                                                        view_for_content.clone();
                                                                    move |_: &InputMoveDown,
                                                                          _,
                                                                          cx| {
                                                                        cx.stop_propagation();
                                                                        view.update(
                                                                            cx,
                                                                            |studio, cx| {
                                                                                studio
                                                                                    .tree_locale_move_selection(
                                                                                        proj_ix, 1,
                                                                                        cx,
                                                                                    );
                                                                            },
                                                                        );
                                                                    }
                                                                })
                                                                .capture_action({
                                                                    let view =
                                                                        view_for_content.clone();
                                                                    move |_: &InputMoveUp, _, cx| {
                                                                        cx.stop_propagation();
                                                                        view.update(
                                                                            cx,
                                                                            |studio, cx| {
                                                                                studio
                                                                                    .tree_locale_move_selection(
                                                                                        proj_ix, -1,
                                                                                        cx,
                                                                                    );
                                                                            },
                                                                        );
                                                                    }
                                                                })
                                                                .capture_action({
                                                                    let view =
                                                                        view_for_content.clone();
                                                                    let pop =
                                                                        popover_entity.clone();
                                                                    move |action: &InputEnter,
                                                                          window,
                                                                          cx| {
                                                                        if action.shift {
                                                                            return;
                                                                        }
                                                                        cx.stop_propagation();
                                                                        let confirmed = view.update(
                                                                            cx,
                                                                            |studio, cx| {
                                                                                studio
                                                                                    .tree_locale_confirm_selection(
                                                                                        proj_ix,
                                                                                        window,
                                                                                        cx,
                                                                                    )
                                                                            },
                                                                        );
                                                                        if confirmed {
                                                                            pop.update(
                                                                                cx,
                                                                                |st, cx| {
                                                                                    st.dismiss(
                                                                                        window, cx,
                                                                                    );
                                                                                },
                                                                            );
                                                                        }
                                                                    }
                                                                })
                                                                .capture_action({
                                                                    let pop =
                                                                        popover_entity.clone();
                                                                    move |_: &InputEscape,
                                                                          window,
                                                                          cx| {
                                                                        cx.stop_propagation();
                                                                        pop.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                    }
                                                                })
                                                                .on_action({
                                                                    let view =
                                                                        view_for_content.clone();
                                                                    move |_: &TreeSelectDown,
                                                                          _,
                                                                          cx| {
                                                                        view.update(
                                                                            cx,
                                                                            |studio, cx| {
                                                                                studio
                                                                                    .tree_locale_move_selection(
                                                                                        proj_ix, 1,
                                                                                        cx,
                                                                                    );
                                                                            },
                                                                        );
                                                                    }
                                                                })
                                                                .on_action({
                                                                    let view =
                                                                        view_for_content.clone();
                                                                    move |_: &TreeSelectUp,
                                                                          _,
                                                                          cx| {
                                                                        view.update(
                                                                            cx,
                                                                            |studio, cx| {
                                                                                studio
                                                                                    .tree_locale_move_selection(
                                                                                        proj_ix, -1,
                                                                                        cx,
                                                                                    );
                                                                            },
                                                                        );
                                                                    }
                                                                })
                                                                .on_action(
                                                                    |_: &TreeSelectLeft, _, _| {},
                                                                )
                                                                .on_action(
                                                                    |_: &TreeSelectRight, _, _| {},
                                                                )
                                                                .on_action({
                                                                    let view =
                                                                        view_for_content.clone();
                                                                    let pop =
                                                                        popover_entity.clone();
                                                                    move |_: &TreeConfirm,
                                                                          window,
                                                                          cx| {
                                                                        let confirmed = view.update(
                                                                            cx,
                                                                            |studio, cx| {
                                                                                studio
                                                                                    .tree_locale_confirm_selection(
                                                                                        proj_ix,
                                                                                        window,
                                                                                        cx,
                                                                                    )
                                                                            },
                                                                        );
                                                                        if confirmed {
                                                                            pop.update(
                                                                                cx,
                                                                                |st, cx| {
                                                                                    st.dismiss(
                                                                                        window, cx,
                                                                                    );
                                                                                },
                                                                            );
                                                                        }
                                                                    }
                                                                })
                                                                .child(
                                                                    Input::new(&search_for_content)
                                                                        .accessibility_id(format!(
                                                                            "sidebar.project.{proj_ix}.locale-search"
                                                                        ))
                                                                        .aria_label(t(
                                                                            keys::TOOLTIP_TREE_ADD_LOCALE_SEARCH,
                                                                        ))
                                                                        .small()
                                                                        .suffix(if has_query {
                                                                            Button::new(
                                                                                "tree-locale-search-clear",
                                                                            )
                                                                            .accessibility_id(format!(
                                                                                "sidebar.project.{proj_ix}.locale-search.clear"
                                                                            ))
                                                                            .accessibility_label(t(
                                                                                keys::TOOLTIP_TREE_ADD_LOCALE_CLEAR,
                                                                            ))
                                                                            .tooltip(t(
                                                                                keys::TOOLTIP_TREE_ADD_LOCALE_CLEAR,
                                                                            ))
                                                                            .xsmall()
                                                                            .ghost()
                                                                            .icon(IconName::X)
                                                                            .on_click(
                                                                                move |_,
                                                                                      window,
                                                                                      cx| {
                                                                                    search_for_clear
                                                                                        .update(
                                                                                            cx,
                                                                                            |input,
                                                                                             cx| {
                                                                                                input
                                                                                                    .set_value(
                                                                                                        "",
                                                                                                        window,
                                                                                                        cx,
                                                                                                    );
                                                                                            },
                                                                                        );
                                                                                },
                                                                            )
                                                                            .into_any_element()
                                                                        } else {
                                                                            div().into_any_element()
                                                                        }),
                                                                )
                                                                .child(if matches.is_empty() {
                                                                    div()
                                                                        .px_2()
                                                                        .py_3()
                                                                        .text_xs()
                                                                        .text_color(
                                                                            cx.theme()
                                                                                .muted_foreground,
                                                                        )
                                                                        .child(t(
                                                                            keys::TREE_ADD_LOCALE_SEARCH_EMPTY,
                                                                        ))
                                                                        .into_any_element()
                                                                } else {
                                                                    div()
                                                                        .relative()
                                                                        .w_full()
                                                                        .child(
                                                                            v_flex()
                                                                                .id((
                                                                                    "tree-locale-menu-scroll",
                                                                                    proj_ix,
                                                                                ))
                                                                                .w_full()
                                                                                .max_h(px(260.))
                                                                                .gap_0p5()
                                                                                .overflow_y_scroll()
                                                                                .track_scroll(
                                                                                    &scroll_handle,
                                                                                )
                                                                                .children(
                                                                                    matches
                                                                                        .into_iter()
                                                                                        .enumerate()
                                                                                        .map(|(loc_ix, loc)| {
                                                                                            let view_click = view_for_content.clone();
                                                                                            let pop_close = popover_entity.clone();
                                                                                            let tag = loc.tag.to_string();
                                                                                            let is_highlighted = loc_ix == selected_ix;
                                                                                            let show_native = !loc
                                                                                                .native_name
                                                                                                .eq_ignore_ascii_case(loc.english_name);
                                                                                            let opt_tip = tf(
                                                                                                keys::TOOLTIP_TREE_ADD_LOCALE_OPTION,
                                                                                                &[
                                                                                                    ("name", loc.english_name.into()),
                                                                                                    ("tag", loc.tag.into()),
                                                                                                ],
                                                                                            );

                                                                                            h_flex()
                                                                                                .id((
                                                                                                    "tree-locale-option",
                                                                                                    loc_ix,
                                                                                                ))
                                                                                                .accessibility_id(format!(
                                                                                                    "sidebar.project.{proj_ix}.locale-option.{}",
                                                                                                    loc.tag
                                                                                                ))
                                                                                                .aria_label(opt_tip.clone())
                                                                                                .tooltip(text_tooltip(opt_tip))
                                                                                                .w_full()
                                                                                                .px_2()
                                                                                                .py_1()
                                                                                                .gap_2()
                                                                                                .items_center()
                                                                                                .rounded(cx.theme().radius * 0.75)
                                                                                                .when(is_highlighted, |d| {
                                                                                                    d.bg(cx.theme().accent)
                                                                                                })
                                                                                                .cursor_pointer()
                                                                                                .hover(|s| s.bg(cx.theme().accent))
                                                                                                .on_click(move |_, window, cx| {
                                                                                                    let tag = tag.clone();
                                                                                                    view_click.update(cx, |studio, cx| {
                                                                                                        studio.add_target_locale(
                                                                                                            proj_ix,
                                                                                                            tag,
                                                                                                            window,
                                                                                                            cx,
                                                                                                        );
                                                                                                    });
                                                                                                    pop_close.update(cx, |st, cx| {
                                                                                                        st.dismiss(window, cx);
                                                                                                    });
                                                                                                })
                                                                                                .child(
                                                                                                    div()
                                                                                                        .w(px(56.))
                                                                                                        .flex_shrink_0()
                                                                                                        .font_family(
                                                                                                            cx.theme()
                                                                                                                .mono_font_family
                                                                                                                .clone(),
                                                                                                        )
                                                                                                        .text_xs()
                                                                                                        .font_semibold()
                                                                                                        .text_color(cx.theme().foreground)
                                                                                                        .child(SharedString::from(loc.tag)),
                                                                                                )
                                                                                                .child(
                                                                                                    div()
                                                                                                        .flex_1()
                                                                                                        .min_w_0()
                                                                                                        .text_xs()
                                                                                                        .text_color(cx.theme().foreground)
                                                                                                        .truncate()
                                                                                                        .child(if show_native {
                                                                                                            SharedString::from(format!(
                                                                                                                "{} ({})",
                                                                                                                loc.english_name,
                                                                                                                loc.native_name
                                                                                                            ))
                                                                                                        } else {
                                                                                                            SharedString::from(loc.english_name)
                                                                                                        }),
                                                                                                )
                                                                                        }),
                                                                                ),
                                                                        )
                                                                        .vertical_scrollbar(
                                                                            &scroll_handle,
                                                                        )
                                                                        .into_any_element()
                                                                })
                                                        })
                                                        .into_any_element()
                                                    }),
                                            )
                                        })
                                        .when_some(locale_add_target, |row, (proj_ix, loc)| {
                                            let locked = ai_locked_projects.contains(&proj_ix);
                                            let hover_group = row_group.clone();
                                            let add_file_tip = tf(
                                                keys::TOOLTIP_TREE_ADD_FILE,
                                                &[("locale", loc.as_str().into())],
                                            );
                                            let loc_a11y = loc.clone();
                                            row.child(
                                                div()
                                                    .id(("locale-add-file-wrap", ix))
                                                    .opacity(0.)
                                                    .group_hover(hover_group, |s| s.opacity(1.))
                                                    .child(
                                                        Button::new(("locale-add-file-btn", ix))
                                                            .accessibility_id(format!(
                                                                "sidebar.locale.{proj_ix}.{loc_a11y}.add-file"
                                                            ))
                                                            .accessibility_label(
                                                                add_file_tip.clone(),
                                                            )
                                                            .tooltip(add_file_tip)
                                                            .xsmall()
                                                            .ghost()
                                                            .disabled(locked)
                                                            .icon(IconName::Plus)
                                                            .on_click(move |_, window, cx| {
                                                                cx.stop_propagation();
                                                                let loc = loc.clone();
                                                                view_for_add.update(
                                                                    cx,
                                                                    |studio, cx| {
                                                                        studio
                                                                            .open_new_file_dialog(
                                                                                proj_ix, loc,
                                                                                window, cx,
                                                                            );
                                                                    },
                                                                );
                                                            }),
                                                    ),
                                            )
                                        })
                                        .when_some(output_add_project, |row, proj_ix| {
                                            let locked = ai_locked_projects.contains(&proj_ix);
                                            let has_available = enabled_formats_by_project
                                                .get(proj_ix)
                                                .is_some_and(|used| {
                                                    TargetFormat::ALL
                                                        .iter()
                                                        .any(|fmt| !used.contains(fmt))
                                                });
                                            let disabled = locked || !has_available;
                                            let hover_group = row_group.clone();

                                            row.child(
                                                div()
                                                    .id(("output-add-target-wrap", ix))
                                                    .opacity(0.)
                                                    .group_hover(hover_group, |s| s.opacity(1.))
                                                    .on_click(|_, _, cx| cx.stop_propagation())
                                                    .child(if disabled {
                                                        Button::new(("output-add-target-btn", ix))
                                                            .accessibility_id(format!(
                                                                "sidebar.output.{proj_ix}.add-target"
                                                            ))
                                                            .accessibility_label(t(
                                                                keys::TOOLTIP_TREE_ADD_TARGET,
                                                            ))
                                                            .tooltip(t(
                                                                keys::TOOLTIP_TREE_ADD_TARGET,
                                                            ))
                                                            .xsmall()
                                                            .ghost()
                                                            .disabled(true)
                                                            .icon(IconName::Plus)
                                                            .into_any_element()
                                                    } else {
                                                        let view_for_menu = view_for_output.clone();
                                                        Button::new(("output-add-target-btn", ix))
                                                            .accessibility_id(format!(
                                                                "sidebar.output.{proj_ix}.add-target"
                                                            ))
                                                            .accessibility_label(t(
                                                                keys::TOOLTIP_TREE_ADD_TARGET,
                                                            ))
                                                            .tooltip(t(
                                                                keys::TOOLTIP_TREE_ADD_TARGET,
                                                            ))
                                                            .xsmall()
                                                            .ghost()
                                                            .icon(IconName::Plus)
                                                            .dropdown_menu(
                                                                move |mut menu, _window, cx| {
                                                                    let used: HashSet<
                                                                        TargetFormat,
                                                                    > = view_for_menu
                                                                        .read(cx)
                                                                        .model
                                                                        .projects
                                                                        .get(proj_ix)
                                                                        .map(|p| {
                                                                            p.draft
                                                                                .targets
                                                                                .iter()
                                                                                .map(|t| t.format)
                                                                                .collect()
                                                                        })
                                                                        .unwrap_or_default();
                                                                    menu = menu
                                                                        .scrollable(true)
                                                                        .max_h(px(320.));
                                                                    let mut sorted_formats: Vec<(
                                                                        TargetFormat,
                                                                        String,
                                                                    )> = TargetFormat::ALL
                                                                        .iter()
                                                                        .copied()
                                                                        .map(|fmt| {
                                                                            (
                                                                                fmt,
                                                                                target_format_label(
                                                                                    fmt,
                                                                                ),
                                                                            )
                                                                        })
                                                                        .collect();
                                                                    sorted_formats.sort_by(
                                                                        |(_, a), (_, b)| {
                                                                            a.to_ascii_lowercase()
                                                                                .cmp(
                                                                                    &b.to_ascii_lowercase(),
                                                                                )
                                                                                .then_with(|| {
                                                                                    a.cmp(b)
                                                                                })
                                                                        },
                                                                    );
                                                                    for (fmt, label) in
                                                                        sorted_formats
                                                                    {
                                                                        let is_configured =
                                                                            used.contains(&fmt);
                                                                        let view_click =
                                                                            view_for_menu.clone();
                                                                        menu = menu.item(
                                                                            PopupMenuItem::new(
                                                                                label,
                                                                            )
                                                                            .disabled(is_configured)
                                                                            .on_click(
                                                                                move |_,
                                                                                      window,
                                                                                      cx| {
                                                                                    if is_configured {
                                                                                        return;
                                                                                    }
                                                                                    view_click
                                                                                        .update(
                                                                                            cx,
                                                                                            |studio,
                                                                                             cx| {
                                                                                                studio.add_output_target(
                                                                                                    proj_ix,
                                                                                                    fmt,
                                                                                                    window,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                },
                                                                            ),
                                                                        );
                                                                    }
                                                                    menu
                                                                },
                                                            )
                                                            .into_any_element()
                                                    }),
                                            )
                                        }),
                                )
                        })
                        .context_menu(move |_, entry, menu, window, cx| {
                            let item_id = entry.item().id.to_string();
                            build_tree_context_menu(view_ctx.clone(), &item_id, menu, window, cx)
                        }),
                    )
                    .into_any_element()
            })
    }

    fn render_center_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_project_summary = self.model.is_viewing_project_summary();
        let is_output = self.model.is_viewing_output();
        let is_ai_locked = self.is_active_project_ai_locked();
        let is_config_file = self.is_active_config_file();
        let config_mode = self.effective_config_editor_mode();

        let active_binary_output: Option<Arc<[u8]>> = self
            .model
            .active_output_file()
            .and_then(|(_, file)| file.binary_content.as_deref())
            .map(Arc::from);

        let (status_path, status_locale, status_language, output_format_label) =
            if is_project_summary {
                let project_name = self
                    .model
                    .active_project()
                    .map(|p| p.config.project.name.clone())
                    .unwrap_or_else(|| t(keys::SUMMARY_VIEW_LABEL));
                let locale = self
                    .model
                    .active_project()
                    .map(|p| p.config.project.source_locale.clone())
                    .filter(|s| !s.is_empty());
                let output_summary = self
                    .model
                    .active_project()
                    .and_then(|p| p.report.as_ref())
                    .map(|r| {
                        let target_count = r.targets.len();
                        let file_count: usize = r.targets.iter().map(|t| t.files.len()).sum();
                        tf(
                            keys::STATUS_OUTPUT_SUMMARY,
                            &[
                                ("targets", target_count.into()),
                                ("files", file_count.into()),
                            ],
                        )
                    });
                (
                    project_name,
                    locale,
                    Some(t(keys::SUMMARY_VIEW_LABEL)),
                    output_summary,
                )
            } else if let Some((target, file)) = self.model.active_output_file() {
                let path = self
                    .model
                    .active_project()
                    .map(|p| p.output_display_path(target, file))
                    .unwrap_or_else(|| file.relative_path.display().to_string());
                let lang_label = if file.is_binary() {
                    t(keys::STATUS_BINARY)
                } else {
                    PolyglotLanguage::from_target_file(target.format, &file.relative_path)
                        .display_name()
                };
                (
                    path,
                    None,
                    Some(lang_label),
                    Some(target_format_label(target.format)),
                )
            } else if let Some(path) = self.model.active_file() {
                let rel = self
                    .model
                    .active_project()
                    .and_then(|proj| path.strip_prefix(&proj.root_dir).ok())
                    .unwrap_or(path)
                    .display()
                    .to_string();
                let lang = PolyglotLanguage::from_source_path(path);
                let locale = self.model.active_file_locale().map(str::to_owned);
                let output_summary = self
                    .model
                    .active_project()
                    .and_then(|p| p.report.as_ref())
                    .map(|r| {
                        let target_count = r.targets.len();
                        let file_count: usize = r.targets.iter().map(|t| t.files.len()).sum();
                        tf(
                            keys::STATUS_OUTPUT_SUMMARY,
                            &[
                                ("targets", target_count.into()),
                                ("files", file_count.into()),
                            ],
                        )
                    });
                (rel, locale, Some(lang.display_name()), output_summary)
            } else {
                (t(keys::EDITOR_NO_FILE), None, None, None)
            };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .when(is_ai_locked, |col| {
                col.child(
                    h_flex()
                        .px_3()
                        .py_1p5()
                        .border_b_1()
                        .border_color(cx.theme().primary.opacity(0.35))
                        .bg(cx.theme().primary.opacity(0.10))
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .child(Spinner::new().xsmall().color(cx.theme().primary))
                                .child(
                                    Icon::new(IconName::Bot)
                                        .size_3p5()
                                        .text_color(cx.theme().primary),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .truncate()
                                        .child(t(keys::BANNER_AI_CONTROL_MESSAGE)),
                                ),
                        )
                        .child(
                            Button::new("ai-control-banner-stop-btn")
                                .accessibility_id("editor.ai-lock.stop")
                                .xsmall()
                                .danger()
                                .icon(IconName::Square)
                                .label(t(keys::AI_CHAT_STOP_BTN))
                                .tooltip(t(keys::TOOLTIP_EDITOR_AI_STOP))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.stop_active_ai_turn(window, cx);
                                })),
                        ),
                )
            })
            .child(if is_project_summary {
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.project_summary.clone())
                    .into_any_element()
            } else if is_output {
                if let Some(bytes) = active_binary_output {
                    render_binary_hex_viewer(bytes, cx)
                } else {
                    div()
                        .id("editor-output-wrap")
                        .accessibility_id("editor.output")
                        .flex_1()
                        .min_h_0()
                        .child(
                            Editor::new(&self.output_editor)
                                .aria_label(t(keys::TOOLTIP_EDITOR_OUTPUT))
                                .readonly(true)
                                .bordered(false)
                                .size_full(),
                        )
                        .into_any_element()
                }
            } else if is_config_file && config_mode == ConfigEditorMode::Gui {
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.config_editor.clone())
                    .into_any_element()
            } else if self.model.active_file().is_some() {
                div()
                    .id("editor-source-wrap")
                    .accessibility_id("editor.source")
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(&self.source_editor)
                            .aria_label(t(keys::TOOLTIP_EDITOR_SOURCE))
                            .readonly(is_ai_locked)
                            .bordered(false)
                            .size_full(),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(t(keys::EDITOR_EMPTY_HEADING)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("empty-open-btn")
                                    .accessibility_id("editor.empty.open-project")
                                    .xsmall()
                                    .text_xs()
                                    .primary()
                                    .icon(IconName::FolderOpen)
                                    .label(t(keys::EDITOR_EMPTY_OPEN_BTN))
                                    .tooltip(t(keys::TOOLTIP_EDITOR_EMPTY_OPEN))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.on_open_project_click(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("empty-new-btn")
                                    .accessibility_id("editor.empty.new-project")
                                    .xsmall()
                                    .text_xs()
                                    .secondary()
                                    .icon(IconName::FilePlus)
                                    .label(t(keys::EDITOR_EMPTY_NEW_BTN))
                                    .tooltip(t(keys::TOOLTIP_EDITOR_EMPTY_NEW))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.on_new_project_click(window, cx);
                                    })),
                            ),
                    )
                    .when(!self.settings.recent_projects.is_empty(), |col| {
                        let recents: Vec<PathBuf> = self
                            .settings
                            .recent_projects
                            .iter()
                            .take(5)
                            .cloned()
                            .collect();
                        col.child(
                            v_flex()
                                .w(px(360.))
                                .max_w_full()
                                .pt_4()
                                .gap_1()
                                .child(
                                    div()
                                        .px_2()
                                        .pb_0p5()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(t(keys::EDITOR_EMPTY_RECENT_HEADING)),
                                )
                                .children(recents.into_iter().enumerate().map(|(ix, path)| {
                                    let display_path = abbreviate_home(&path);
                                    let name = path
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .filter(|n| !n.is_empty())
                                        .map(str::to_owned)
                                        .unwrap_or_else(|| display_path.clone());
                                    let show_path = name != display_path;
                                    let recent_tip = tf(
                                        keys::TOOLTIP_EDITOR_EMPTY_RECENT,
                                        &[("path", display_path.as_str().into())],
                                    );

                                    h_flex()
                                        .id(("empty-recent-proj", ix))
                                        .accessibility_id(format!("editor.empty.recent.{ix}"))
                                        .aria_label(recent_tip.clone())
                                        .tooltip(text_tooltip(recent_tip))
                                        .w_full()
                                        .items_center()
                                        .gap_2()
                                        .px_2()
                                        .py_1()
                                        .rounded(cx.theme().radius)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(cx.theme().accent))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.on_open_recent_project(&path, window, cx);
                                        }))
                                        .child(
                                            Icon::new(IconName::Folder)
                                                .size_3()
                                                .flex_none()
                                                .text_color(cx.theme().muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_medium()
                                                .flex_none()
                                                .text_color(cx.theme().foreground)
                                                .child(name),
                                        )
                                        .when(show_path, |row| {
                                            row.child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .truncate()
                                                    .child(display_path),
                                            )
                                        })
                                })),
                        )
                    })
                    .into_any_element()
            })
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .min_h(px(26.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().tab_bar)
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
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(status_path),
                            )
                            .when_some(status_locale, |row, loc| {
                                row.child(Tag::secondary().small().child(loc))
                            })
                            .when_some(status_language, |row, lang| {
                                row.child(Tag::secondary().small().outline().child(lang))
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1p5()
                            .when(is_ai_locked && !is_output, |row| {
                                row.child(
                                    Tag::warning()
                                        .small()
                                        .outline()
                                        .child(t(keys::STATUS_AI_READONLY)),
                                )
                            })
                            .when(is_output, |row| {
                                row.child(
                                    Tag::warning()
                                        .small()
                                        .outline()
                                        .child(t(keys::STATUS_READ_ONLY)),
                                )
                            })
                            .when(is_config_file, |row| {
                                let selected_ix = match config_mode {
                                    ConfigEditorMode::Gui => 0,
                                    ConfigEditorMode::Toml => 1,
                                };
                                row.child(
                                    TabBar::new("config-editor-mode-tabs")
                                        .segmented()
                                        .xsmall()
                                        .selected_index(selected_ix)
                                        .child(
                                            Tab::new()
                                                .accessibility_id("editor.config-mode.gui")
                                                .aria_label(t(keys::CONFIG_MODE_GUI))
                                                .tooltip(text_tooltip(t(
                                                    keys::TOOLTIP_CONFIG_MODE_GUI,
                                                )))
                                                .label(t(keys::CONFIG_MODE_GUI)),
                                        )
                                        .child(
                                            Tab::new()
                                                .accessibility_id("editor.config-mode.toml")
                                                .aria_label(t(keys::CONFIG_MODE_TOML))
                                                .tooltip(text_tooltip(t(
                                                    keys::TOOLTIP_CONFIG_MODE_TOML,
                                                )))
                                                .label(t(keys::CONFIG_MODE_TOML)),
                                        )
                                        .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                            let next = if *ix == 0 {
                                                ConfigEditorMode::Gui
                                            } else {
                                                ConfigEditorMode::Toml
                                            };
                                            this.set_config_editor_mode(next, window, cx);
                                        })),
                                )
                            })
                            .when_some(output_format_label, |row, label| {
                                row.child(Tag::secondary().small().child(label))
                            }),
                    ),
            )
    }

    fn render_diagnostics_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let diagnostics = self.model.active_diagnostics();
        let last_err = self.model.last_compile_error().map(str::to_owned);
        let project_root = self.model.active_project().map(|p| p.root_dir.clone());
        let err_count = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count();
        let warn_count = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count();

        v_flex()
            .size_full()
            .min_w_0()
            .bg(cx.theme().sidebar)
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(keys::DIAGNOSTICS_HEADING)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(Tag::danger().small().outline().child(tf(
                                keys::DIAGNOSTICS_ERROR_COUNT,
                                &[("count", err_count.into())],
                            )))
                            .child(Tag::warning().small().outline().child(tf(
                                keys::DIAGNOSTICS_WARNING_COUNT,
                                &[("count", warn_count.into())],
                            )))
                            .child(self.panel_close_button(
                                "close-diagnostics-btn",
                                "diagnostics.close",
                                t(keys::TOOLTIP_DIAGNOSTICS_CLOSE),
                                |this, cx| this.set_diagnostics_visible(false, cx),
                                cx,
                            )),
                    ),
            )
            .child(
                div().flex_1().min_w_0().min_h_0().child(
                    div()
                        .id("diagnostics-scroll")
                        .size_full()
                        .overflow_scrollbar()
                        .child(
                            v_flex()
                                .min_w_full()
                                .p_2()
                                .gap_1p5()
                                .when_some(last_err.clone(), |col, msg| {
                                    col.child(
                                        h_flex()
                                            .items_start()
                                            .gap_2()
                                            .p_2()
                                            .rounded(cx.theme().radius)
                                            .bg(cx.theme().danger.opacity(0.12))
                                            .child(
                                                Icon::new(IconName::CircleX)
                                                    .size_3p5()
                                                    .flex_none()
                                                    .mt_0p5()
                                                    .text_color(cx.theme().danger),
                                            )
                                            .child(div().flex_1().min_w_0().text_xs().child(msg)),
                                    )
                                })
                                .when(diagnostics.is_empty() && last_err.is_none(), |col| {
                                    col.child(
                                        div()
                                            .p_2()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(t(keys::DIAGNOSTICS_EMPTY)),
                                    )
                                })
                                .children(diagnostics.into_iter().enumerate().map(|(ix, diag)| {
                                    let is_err = diag.severity == Severity::Error;
                                    let icon = if is_err {
                                        IconName::CircleX
                                    } else {
                                        IconName::TriangleAlert
                                    };
                                    let icon_color = if is_err {
                                        cx.theme().danger
                                    } else {
                                        cx.theme().warning
                                    };
                                    let code_label = SharedString::from(diag.code.as_str());
                                    let target_label = diag
                                        .target_id
                                        .as_deref()
                                        .map(|id| SharedString::from(format!("target:{id}")));
                                    let locale_label = diag
                                        .locale
                                        .as_deref()
                                        .map(|l| SharedString::from(l.to_string()));
                                    let msg_id_label = diag
                                        .message_id
                                        .as_deref()
                                        .map(|id| SharedString::from(id.to_string()));
                                    let message_text = SharedString::from(diag.message.clone());
                                    let location_text = diag.file.as_ref().map(|file| {
                                        let rel = project_root
                                            .as_deref()
                                            .and_then(|root| file.strip_prefix(root).ok())
                                            .unwrap_or(file.as_path());
                                        let mut loc = rel.display().to_string();
                                        if let Some(line) = diag.line {
                                            loc.push_str(&format!(":{line}"));
                                            if let Some(col) = diag.column {
                                                loc.push_str(&format!(":{col}"));
                                            }
                                        }
                                        SharedString::from(loc)
                                    });
                                    let diag_span = diag.file.as_ref().map(|file| SpanInfo {
                                        file: Some(file.clone()),
                                        line: diag.line,
                                        column: diag.column,
                                    });
                                    let diag_tip = if let Some(ref loc) = location_text {
                                        tf(
                                            keys::TOOLTIP_DIAGNOSTICS_ROW,
                                            &[("location", loc.as_ref().into())],
                                        )
                                    } else {
                                        tf(
                                            keys::TOOLTIP_DIAGNOSTICS_ROW_NO_LOCATION,
                                            &[("code", diag.code.as_str().into())],
                                        )
                                    };

                                    v_flex()
                                        .id(("diag-row", ix))
                                        .accessibility_id(format!("diagnostics.row.{ix}"))
                                        .aria_label(diag_tip.clone())
                                        .tooltip(text_tooltip(diag_tip))
                                        .gap_1()
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(cx.theme().border.opacity(0.6))
                                        .hover(|s| s.bg(cx.theme().accent))
                                        .when_some(diag_span, |row, span| {
                                            row.cursor_pointer().on_click(cx.listener(
                                                move |studio, _, window, cx| {
                                                    studio.jump_to_span(&span, window, cx);
                                                },
                                            ))
                                        })
                                        // Line 1: severity icon, code badge, target, locale, message ID
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    Icon::new(icon)
                                                        .size_3p5()
                                                        .flex_none()
                                                        .text_color(icon_color),
                                                )
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .px_1p5()
                                                        .py_0p5()
                                                        .rounded(px(4.))
                                                        .bg(icon_color.opacity(0.14))
                                                        .font_family(
                                                            cx.theme().mono_font_family.clone(),
                                                        )
                                                        .text_xs()
                                                        .font_semibold()
                                                        .text_color(icon_color)
                                                        .child(code_label),
                                                )
                                                .when_some(target_label, |row, target| {
                                                    row.child(
                                                        div()
                                                            .flex_none()
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded(px(4.))
                                                            .bg(cx.theme().secondary)
                                                            .text_xs()
                                                            .text_color(cx.theme().muted_foreground)
                                                            .child(target),
                                                    )
                                                })
                                                .when_some(locale_label, |row, loc| {
                                                    row.child(
                                                        div()
                                                            .flex_none()
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded(px(4.))
                                                            .bg(cx.theme().secondary)
                                                            .text_xs()
                                                            .text_color(cx.theme().muted_foreground)
                                                            .child(loc),
                                                    )
                                                })
                                                .when_some(msg_id_label, |row, msg_id| {
                                                    row.child(
                                                        div()
                                                            .flex_none()
                                                            .font_family(
                                                                cx.theme().mono_font_family.clone(),
                                                            )
                                                            .text_xs()
                                                            .font_medium()
                                                            .text_color(cx.theme().foreground)
                                                            .child(msg_id),
                                                    )
                                                }),
                                        )
                                        // Line 2: human-readable diagnostic message
                                        .child(
                                            div()
                                                .pl_5()
                                                .text_xs()
                                                .text_color(cx.theme().foreground)
                                                .child(message_text),
                                        )
                                        // Line 3: relative file location (line:col)
                                        .when_some(location_text, |col, loc| {
                                            col.child(
                                                div()
                                                    .pl_5()
                                                    .font_family(
                                                        cx.theme().mono_font_family.clone(),
                                                    )
                                                    .text_xs()
                                                    .whitespace_nowrap()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(loc),
                                            )
                                        })
                                })),
                        ),
                ),
            )
    }

    fn render_center_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let studio = cx.entity().clone();
        v_resizable("polyglot-center-split")
            .on_resize(move |state: &Entity<ResizableState>, window, cx| {
                let sizes = state.read(cx).sizes().clone();
                if let Some(&diag_px) = sizes.get(1) {
                    let h = f32::from(diag_px);
                    studio.update(cx, |s, cx| {
                        if s.show_diagnostics && h >= 110.0 {
                            s.diagnostics_height = h.clamp(110.0, 460.0);
                            s.schedule_session_save(window, cx);
                        }
                    });
                }
            })
            .child(resizable_panel().child(self.render_center_editor(cx)))
            .child(
                resizable_panel()
                    .visible(self.show_diagnostics)
                    .size(px(self.diagnostics_height))
                    .size_range(px(110.)..px(460.))
                    .child(self.render_diagnostics_panel(cx)),
            )
    }

    fn render_ai_chat_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_project = self.model.active_project().is_some();
        let session = self.active_ai_session();
        let is_streaming = has_project && session.streaming;
        let is_empty_conversation = session.is_empty_conversation();
        let show_no_keys = has_project && !self.ai_models_loading && !self.ai_has_models;
        let controls_disabled = !has_project || show_no_keys;
        let active_project_format = self
            .model
            .active_project()
            .and_then(|p| p.draft.project.source_format)
            .map(source_format_label);
        let quick_prompts = [
            t(keys::AI_CHAT_QUICK_PROMPT_1),
            t(keys::AI_CHAT_QUICK_PROMPT_2),
            t(keys::AI_CHAT_QUICK_PROMPT_3),
        ];

        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(
                h_flex()
                    .px_2p5()
                    .py_1p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::Bot)
                            .size_3p5()
                            .flex_shrink_0()
                            .text_color(if has_project {
                                cx.theme().primary
                            } else {
                                cx.theme().muted_foreground
                            }),
                    )
                    .child(div().flex_1().min_w_0().child(
                        if has_project && self.ai_models_loading {
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .px_2()
                                .child(Spinner::new().xsmall())
                                .child(
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(t(keys::AI_CHAT_MODELS_LOADING)),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .id("ai-model-select-wrap")
                                .accessibility_id("ai.model-select")
                                .w_full()
                                .tooltip(text_tooltip(t(keys::TOOLTIP_AI_MODEL_SELECT)))
                                .child(
                                    Select::new(&self.model_select)
                                        .accessibility_label(t(keys::TOOLTIP_AI_MODEL_SELECT))
                                        .xsmall()
                                        .disabled(controls_disabled || is_streaming)
                                        .placeholder(t(keys::AI_CHAT_MODEL_PLACEHOLDER))
                                        .search_placeholder(t(keys::AI_CHAT_MODEL_SEARCH))
                                        .menu_width(px((self.ai_panel_width - 36.0).max(240.0)))
                                        .menu_max_h(px(320.))
                                        .w_full(),
                                )
                                .into_any_element()
                        },
                    ))
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_0p5()
                            .child(
                                Button::new("ai-open-keys-btn")
                                    .accessibility_id("ai.open-keys")
                                    .accessibility_label(t(keys::TOOLTIP_AI_OPEN_KEYS))
                                    .tooltip(t(keys::TOOLTIP_AI_OPEN_KEYS))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::KeyRound)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_settings_dialog(1, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("ai-refresh-models-btn")
                                    .accessibility_id("ai.refresh-models")
                                    .accessibility_label(t(keys::TOOLTIP_AI_REFRESH_MODELS))
                                    .tooltip(t(keys::TOOLTIP_AI_REFRESH_MODELS))
                                    .xsmall()
                                    .ghost()
                                    .disabled(!has_project)
                                    .icon(IconName::RefreshCw)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.refresh_ai_models(window, cx);
                                    })),
                            )
                            .when(has_project && !is_empty_conversation, |row| {
                                row.child(
                                    Button::new("clear-ai-chat-btn")
                                        .accessibility_id("ai.clear-chat")
                                        .xsmall()
                                        .ghost()
                                        .label(t(keys::AI_CHAT_CLEAR_BTN))
                                        .tooltip(t(keys::TOOLTIP_AI_CLEAR_CHAT))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_chat(window, cx);
                                        })),
                                )
                            })
                            .child(self.panel_close_button(
                                "close-ai-chat-btn",
                                "ai.close",
                                t(keys::TOOLTIP_AI_CLOSE),
                                |this, cx| this.set_ai_chat_visible(false, cx),
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .id("ai-chat-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p_3()
                    .child(if !has_project {
                        v_flex()
                            .h_full()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .p_4()
                            .opacity(0.7)
                            .child(
                                Icon::new(IconName::Bot)
                                    .size_6()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::AI_CHAT_NO_PROJECT_TITLE)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_center()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::AI_CHAT_NO_PROJECT_HINT)),
                            )
                            .into_any_element()
                    } else if show_no_keys {
                        v_flex()
                            .gap_3()
                            .p_3()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().background)
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Icon::new(IconName::KeyRound)
                                            .size_4()
                                            .text_color(cx.theme().primary),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .child(t(keys::AI_CHAT_NO_KEYS_TITLE)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().foreground)
                                    .child(t(keys::AI_CHAT_NO_KEYS_INTRO)),
                            )
                            .child(
                                div()
                                    .p_2()
                                    .rounded(cx.theme().radius)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .bg(cx.theme().secondary.opacity(0.45))
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xs()
                                    .text_color(cx.theme().foreground)
                                    .child(
                                        "export ANTHROPIC_API_KEY=\"...\"\nexport OPENAI_API_KEY=\"...\"\nexport GEMINI_API_KEY=\"...\"\nexport OPEN_ROUTER_API_KEY=\"...\"",
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::AI_CHAT_NO_KEYS_MACOS)),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .pt_1()
                                    .child(
                                        Button::new("no-keys-configure-btn")
                                            .accessibility_id("ai.no-keys.configure")
                                            .xsmall()
                                            .primary()
                                            .icon(IconName::KeyRound)
                                            .label(t(keys::AI_CHAT_CONFIGURE_KEYS_BTN))
                                            .tooltip(t(keys::TOOLTIP_AI_CONFIGURE_KEYS))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_settings_dialog(1, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("no-keys-refresh-btn")
                                            .accessibility_id("ai.no-keys.refresh")
                                            .xsmall()
                                            .outline()
                                            .icon(IconName::RefreshCw)
                                            .label(t(keys::AI_CHAT_REFRESH_MODELS_BTN))
                                            .tooltip(t(keys::TOOLTIP_AI_REFRESH_MODELS))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.refresh_ai_models(window, cx);
                                            })),
                                    ),
                            )
                            .into_any_element()
                    } else {
                        v_flex()
                            .gap_2()
                            .children(session.entries.iter().enumerate().map(|(ix, entry)| {
                                match entry {
                                    ChatEntry::Welcome => v_flex()
                                        .id(("chat-welcome", ix))
                                        .gap_1p5()
                                        .p_2p5()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .bg(cx.theme().background)
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_1p5()
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(
                                                            Icon::new(IconName::Bot)
                                                                .size_3()
                                                                .text_color(cx.theme().primary),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_semibold()
                                                                .child(t(keys::AI_CHAT_HEADING)),
                                                        ),
                                                )
                                                .when_some(
                                                    active_project_format.clone(),
                                                    |hdr, fmt| {
                                                        hdr.child(
                                                            Tag::secondary()
                                                                .small()
                                                                .outline()
                                                                .child(fmt),
                                                        )
                                                    },
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().foreground)
                                                .child(t(keys::AI_CHAT_WELCOME)),
                                        )
                                        .when(self.model.active_project().is_none(), |card| {
                                            card.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(t(keys::AI_CHAT_NO_PROJECT_HINT)),
                                            )
                                        })
                                        .into_any_element(),
                                    ChatEntry::User { content } => v_flex()
                                        .id(("chat-user", ix))
                                        .gap_1()
                                        .p_2p5()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(cx.theme().primary.opacity(0.35))
                                        .bg(cx.theme().primary.opacity(0.14))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(cx.theme().primary)
                                                .child(t(keys::AI_CHAT_AUTHOR_YOU)),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().foreground)
                                                .child(content.clone()),
                                        )
                                        .into_any_element(),
                                    ChatEntry::Assistant {
                                        provider_label,
                                        content,
                                        streaming,
                                        ..
                                    } => v_flex()
                                        .id(("chat-asst", ix))
                                        .gap_1()
                                        .p_2p5()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .bg(cx.theme().background)
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_1p5()
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(
                                                            Icon::new(IconName::Bot)
                                                                .size_3()
                                                                .text_color(cx.theme().primary),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_semibold()
                                                                .text_color(cx.theme().foreground)
                                                                .child(provider_label.clone()),
                                                        ),
                                                )
                                                .when(*streaming, |hdr| {
                                                    hdr.child(
                                                        h_flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .child(
                                                                Spinner::new()
                                                                    .xsmall()
                                                                    .color(cx.theme().primary),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(
                                                                        cx.theme().muted_foreground,
                                                                    )
                                                                    .child(t(
                                                                        keys::AI_CHAT_STREAMING_STATUS,
                                                                    )),
                                                            ),
                                                    )
                                                }),
                                        )
                                        .child(if *streaming {
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().foreground)
                                                .child(content.clone())
                                                .into_any_element()
                                        } else {
                                            div()
                                                .text_xs()
                                                .child(TextView::markdown(
                                                    ("chat-asst-md", ix),
                                                    content.clone(),
                                                ))
                                                .into_any_element()
                                        })
                                        .into_any_element(),
                                    ChatEntry::ToolCall {
                                        name,
                                        summary,
                                        status,
                                        detail,
                                        ..
                                    } => {
                                        let status_elem = match status {
                                            ToolCallStatus::Preparing | ToolCallStatus::Running => {
                                                Spinner::new()
                                                    .xsmall()
                                                    .color(cx.theme().primary)
                                                    .into_any_element()
                                            }
                                            ToolCallStatus::Done => Icon::new(IconName::CircleCheck)
                                                .size_3p5()
                                                .text_color(cx.theme().success)
                                                .into_any_element(),
                                            ToolCallStatus::Error => Icon::new(IconName::CircleX)
                                                .size_3p5()
                                                .text_color(cx.theme().danger)
                                                .into_any_element(),
                                        };
                                        let border_col = match status {
                                            ToolCallStatus::Error => {
                                                cx.theme().danger.opacity(0.4)
                                            }
                                            ToolCallStatus::Preparing | ToolCallStatus::Running => {
                                                cx.theme().primary.opacity(0.35)
                                            }
                                            ToolCallStatus::Done => cx.theme().border,
                                        };

                                        v_flex()
                                            .id(("chat-tool", ix))
                                            .gap_1()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(cx.theme().radius)
                                            .border_1()
                                            .border_color(border_col)
                                            .bg(cx.theme().secondary.opacity(0.35))
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1p5()
                                                    .child(
                                                        h_flex()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .child(status_elem)
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(
                                                                        cx.theme().foreground,
                                                                    )
                                                                    .truncate()
                                                                    .child(summary.clone()),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(
                                                                cx.theme().muted_foreground,
                                                            )
                                                            .child(name.clone()),
                                                    ),
                                            )
                                            .when_some(detail.clone(), |card, d| {
                                                card.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(if *status == ToolCallStatus::Error {
                                                            cx.theme().danger
                                                        } else {
                                                            cx.theme().muted_foreground
                                                        })
                                                        .child(d),
                                                )
                                            })
                                            .into_any_element()
                                    }
                                    ChatEntry::Notice { is_error, content } => div()
                                        .id(("chat-notice", ix))
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(cx.theme().radius)
                                        .border_1()
                                        .border_color(if *is_error {
                                            cx.theme().danger.opacity(0.45)
                                        } else {
                                            cx.theme().border
                                        })
                                        .bg(if *is_error {
                                            cx.theme().danger.opacity(0.10)
                                        } else {
                                            cx.theme().secondary.opacity(0.35)
                                        })
                                        .text_xs()
                                        .text_color(if *is_error {
                                            cx.theme().danger
                                        } else {
                                            cx.theme().muted_foreground
                                        })
                                        .child(content.clone())
                                        .into_any_element(),
                                }
                            }))
                            .when(
                                is_empty_conversation && self.ai_has_models && !is_streaming,
                                |col| {
                                    col.child(
                                        v_flex()
                                            .pt_1()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(t(keys::AI_CHAT_QUICK_PROMPTS_LABEL)),
                                            )
                                            .children(quick_prompts.into_iter().enumerate().map(
                                                |(ix, prompt)| {
                                                    let prompt_owned = prompt.clone();
                                                    Button::new(("chat-quick-prompt", ix))
                                                        .accessibility_id(format!(
                                                            "ai.quick-prompt.{ix}"
                                                        ))
                                                        .xsmall()
                                                        .outline()
                                                        .label(prompt)
                                                        .tooltip(t(keys::TOOLTIP_AI_QUICK_PROMPT))
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.start_ai_turn(
                                                                    prompt_owned.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                },
                                            )),
                                    )
                                },
                            )
                            .into_any_element()
                    }),
            )
            .child({
                let line_h = self.chat_input.read(cx).line_height().unwrap_or(px(20.));
                // Medium Textarea height = rows * line_height + 2 * 8px (input_py) + 2px border.
                let send_btn_size = line_h + px(18.);
                let max_input_h = line_h * 5.0 + px(18.);
                let circle_radius = ButtonRounded::Size(send_btn_size * 0.5);
                h_flex()
                    .p_2p5()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .items_center()
                    .when(!has_project, |footer| footer.opacity(0.55))
                    .child(
                        div()
                            .id("ai-chat-input-wrap")
                            .flex_1()
                            .min_w_0()
                            .tooltip(text_tooltip(t(keys::TOOLTIP_AI_CHAT_INPUT)))
                            .on_action(cx.listener(|this, _: &InputEscape, window, cx| {
                                this.focus_handle.focus(window, cx);
                            }))
                            .child(
                                Textarea::new(&self.chat_input)
                                    .accessibility_id("ai.chat-input")
                                    .aria_label(t(keys::TOOLTIP_AI_CHAT_INPUT))
                                    .max_h(max_input_h)
                                    .disabled(controls_disabled),
                            ),
                    )
                    .child(if is_streaming {
                        Button::new("chat-stop-btn")
                            .accessibility_id("ai.chat-stop")
                            .accessibility_label(t(keys::TOOLTIP_AI_CHAT_STOP))
                            .with_size(ComponentSize::Size(px(24.)))
                            .danger()
                            .rounded(circle_radius)
                            .w(send_btn_size)
                            .h(send_btn_size)
                            .icon(IconName::Square)
                            .tooltip(t(keys::TOOLTIP_AI_CHAT_STOP))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.stop_active_ai_turn(window, cx);
                            }))
                            .into_any_element()
                    } else {
                        Button::new("chat-send-btn")
                            .accessibility_id("ai.chat-send")
                            .accessibility_label(t(keys::TOOLTIP_AI_CHAT_SEND))
                            .with_size(ComponentSize::Size(px(26.)))
                            .primary()
                            .rounded(circle_radius)
                            .w(send_btn_size)
                            .h(send_btn_size)
                            .disabled(controls_disabled || self.selected_model.is_none())
                            .icon(IconName::ArrowUp)
                            .tooltip(t(keys::TOOLTIP_AI_CHAT_SEND))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_chat_input(window, cx);
                            }))
                            .into_any_element()
                    })
            })
    }
}

impl Focusable for PolyglotStudio {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PolyglotStudio {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("polyglot-studio-root")
            .accessibility_id("studio.root")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &OpenProject, window, cx| {
                this.on_open_project_click(window, cx);
            }))
            .on_action(cx.listener(|this, action: &OpenRecentProject, window, cx| {
                this.on_open_recent_project(&action.path, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClearRecentProjects, _, cx| {
                this.on_clear_recent_projects(cx);
            }))
            .on_action(cx.listener(|this, _: &NewProject, window, cx| {
                this.on_new_project_click(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseProjectTab, window, cx| {
                if let Some(ix) = this.model.active_project_ix {
                    this.close_project_tab(ix, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &BuildProject, window, cx| {
                if let Some(ix) = this.model.active_project_ix
                    && !this.is_active_project_ai_locked()
                {
                    this.schedule_compile(ix, Duration::ZERO, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.on_open_settings_click(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDiagnosticsPanel, _, cx| {
                this.set_diagnostics_visible(!this.show_diagnostics, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleAiChatPanel, _, cx| {
                this.set_ai_chat_visible(!this.show_ai_chat, cx);
            }))
            .on_action(cx.listener(|this, _: &NextProjectTab, window, cx| {
                let len = this.model.projects.len();
                if len > 1
                    && let Some(cur) = this.model.active_project_ix
                {
                    this.switch_project_tab((cur + 1) % len, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PrevProjectTab, window, cx| {
                let len = this.model.projects.len();
                if len > 1
                    && let Some(cur) = this.model.active_project_ix
                {
                    this.switch_project_tab((cur + len - 1) % len, window, cx);
                }
            }))
            .on_action(|_: &MinimizeWindow, window, _| {
                window.minimize_window();
            })
            .on_action(|_: &ZoomWindow, window, _| {
                window.zoom_window();
            })
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_toolbar(cx))
            .child({
                let studio_resize = cx.entity().clone();
                div().flex_1().min_h_0().child(
                    h_resizable("polyglot-main-split")
                        .on_resize(move |state: &Entity<ResizableState>, window, cx| {
                            let sizes = state.read(cx).sizes().clone();
                            let left = sizes.first().copied().map(f32::from);
                            let right = sizes.get(2).copied().map(f32::from);
                            studio_resize.update(cx, |s, cx| {
                                let mut changed = false;
                                if let Some(w) = left
                                    && w >= 170.0
                                {
                                    s.left_sidebar_width = w.clamp(170.0, 420.0);
                                    changed = true;
                                }
                                if s.show_ai_chat
                                    && let Some(w) = right
                                    && w >= 260.0
                                {
                                    s.ai_panel_width = w.clamp(260.0, 560.0);
                                    changed = true;
                                }
                                if changed {
                                    s.schedule_session_save(window, cx);
                                }
                            });
                        })
                        .child(
                            resizable_panel()
                                .size(px(self.left_sidebar_width))
                                .size_range(px(170.)..px(420.))
                                .child(self.render_left_sidebar(cx)),
                        )
                        .child(resizable_panel().child(self.render_center_pane(cx)))
                        .child(
                            resizable_panel()
                                .visible(self.show_ai_chat)
                                .size(px(self.ai_panel_width))
                                .size_range(px(260.)..px(560.))
                                .child(self.render_ai_chat_panel(cx)),
                        ),
                )
            })
    }
}

fn build_tree_context_menu(
    view: Entity<PolyglotStudio>,
    item_id: &str,
    mut menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let kind = {
        let studio = view.read(cx);
        studio.node_meta.get(item_id).cloned()
    };
    let Some(kind) = kind else {
        return menu;
    };

    let project_flags = |project_ix: usize, cx: &App| -> (bool, bool) {
        let studio = view.read(cx);
        match studio.model.projects.get(project_ix) {
            Some(proj) => (
                proj.is_configured,
                studio.is_project_ai_running(&proj.config_path),
            ),
            None => (false, false),
        }
    };

    match kind {
        TreeNodeKind::WorkspaceRoot { workspace_ix } => {
            let view_close = view.clone();
            menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_CLOSE_WORKSPACE))
                    .icon(IconName::X)
                    .on_click(move |_, window, cx| {
                        view_close.update(cx, |studio, cx| {
                            studio.close_workspace(workspace_ix, window, cx);
                        });
                    }),
            )
        }
        TreeNodeKind::ProjectRoot { project_ix } => {
            let (is_configured, locked) = project_flags(project_ix, cx);
            if is_configured {
                let view_overview = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(t(keys::TREE_CTX_OPEN_OVERVIEW))
                        .icon(IconName::Languages)
                        .on_click(move |_, window, cx| {
                            view_overview.update(cx, |studio, cx| {
                                studio.open_project_overview(project_ix, window, cx);
                            });
                        }),
                );
            }
            let view_config = view.clone();
            let view_build = view.clone();
            let view_close = view.clone();
            menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_OPEN_CONFIG))
                    .icon(IconName::FileCog)
                    .on_click(move |_, window, cx| {
                        view_config.update(cx, |studio, cx| {
                            studio.open_project_config_file(project_ix, None, window, cx);
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(t(keys::TREE_CTX_BUILD_PROJECT))
                    .icon(IconName::RefreshCw)
                    .disabled(!is_configured || locked)
                    .on_click(move |_, window, cx| {
                        view_build.update(cx, |studio, cx| {
                            studio.schedule_compile(project_ix, Duration::ZERO, window, cx);
                        });
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::TREE_CTX_CLOSE_PROJECT))
                    .icon(IconName::X)
                    .on_click(move |_, window, cx| {
                        view_close.update(cx, |studio, cx| {
                            studio.close_project_tab(project_ix, window, cx);
                        });
                    }),
            )
        }
        TreeNodeKind::ConfigFile { project_ix, .. } => {
            let (is_configured, locked) = project_flags(project_ix, cx);
            let view_gui = view.clone();
            let view_toml = view.clone();
            let view_build = view.clone();
            menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_OPEN_CONFIG_GUI))
                    .icon(IconName::FileCog)
                    .on_click(move |_, window, cx| {
                        view_gui.update(cx, |studio, cx| {
                            studio.open_project_config_file(
                                project_ix,
                                Some(ConfigEditorMode::Gui),
                                window,
                                cx,
                            );
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(t(keys::TREE_CTX_OPEN_CONFIG_TOML))
                    .icon(IconName::FileCode)
                    .on_click(move |_, window, cx| {
                        view_toml.update(cx, |studio, cx| {
                            studio.open_project_config_file(
                                project_ix,
                                Some(ConfigEditorMode::Toml),
                                window,
                                cx,
                            );
                        });
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::TREE_CTX_BUILD_PROJECT))
                    .icon(IconName::RefreshCw)
                    .disabled(!is_configured || locked)
                    .on_click(move |_, window, cx| {
                        view_build.update(cx, |studio, cx| {
                            studio.schedule_compile(project_ix, Duration::ZERO, window, cx);
                        });
                    }),
            )
        }
        TreeNodeKind::LocaleFolder { project_ix, locale } => {
            let (_, locked) = project_flags(project_ix, cx);
            let is_source_locale = view
                .read(cx)
                .model
                .projects
                .get(project_ix)
                .is_some_and(|p| p.config.project.source_locale.eq_ignore_ascii_case(&locale));
            let view_new = view.clone();
            let locale_new = locale.clone();
            menu = menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_NEW_FILE))
                    .icon(IconName::FilePlus)
                    .disabled(locked)
                    .on_click(move |_, window, cx| {
                        let locale = locale_new.clone();
                        view_new.update(cx, |studio, cx| {
                            studio.open_new_file_dialog(project_ix, locale, window, cx);
                        });
                    }),
            );
            if !is_source_locale {
                let view_delete = view.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(t(keys::TREE_CTX_DELETE_LOCALE))
                        .icon(IconName::Trash)
                        .danger()
                        .disabled(locked)
                        .on_click(move |_, window, cx| {
                            let locale = locale.clone();
                            view_delete.update(cx, |studio, cx| {
                                studio.open_delete_locale_dialog(project_ix, locale, window, cx);
                            });
                        }),
                );
            }
            menu
        }
        TreeNodeKind::SourceFile {
            project_ix,
            locale,
            path,
        } => {
            let (_, locked) = project_flags(project_ix, cx);
            let view_rename = view.clone();
            let view_delete = view.clone();
            let locale_rename = locale.clone();
            let path_rename = path.clone();

            menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_RENAME))
                    .icon(IconName::Pencil)
                    .disabled(locked)
                    .on_click(move |_, window, cx| {
                        let locale = locale_rename.clone();
                        let path = path_rename.clone();
                        view_rename.update(cx, |studio, cx| {
                            studio.open_rename_file_dialog(project_ix, locale, path, window, cx);
                        });
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::TREE_CTX_DELETE))
                    .icon(IconName::Trash)
                    .danger()
                    .disabled(locked)
                    .on_click(move |_, window, cx| {
                        let locale = locale.clone();
                        let path = path.clone();
                        view_delete.update(cx, |studio, cx| {
                            studio.open_delete_file_dialog(project_ix, locale, path, window, cx);
                        });
                    }),
            )
        }
        TreeNodeKind::OutputRoot { project_ix } => {
            let (is_configured, locked) = project_flags(project_ix, cx);
            let used_formats: HashSet<TargetFormat> = {
                let studio = view.read(cx);
                studio
                    .model
                    .projects
                    .get(project_ix)
                    .map(|p| p.draft.targets.iter().map(|t| t.format).collect())
                    .unwrap_or_default()
            };

            let view_build = view.clone();
            menu = menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_BUILD_ALL_TARGETS))
                    .icon(IconName::RefreshCw)
                    .disabled(!is_configured || locked)
                    .on_click(move |_, window, cx| {
                        view_build.update(cx, |studio, cx| {
                            studio.schedule_compile(project_ix, Duration::ZERO, window, cx);
                        });
                    }),
            );

            if !locked {
                let view_sub = view.clone();
                menu = menu.submenu_with_icon(
                    Some(Icon::new(IconName::Plus)),
                    t(keys::TREE_CTX_ADD_TARGET),
                    window,
                    cx,
                    move |mut sub, _window, _cx| {
                        sub = sub.scrollable(true).max_h(px(320.));
                        let mut sorted_formats: Vec<(TargetFormat, String)> = TargetFormat::ALL
                            .iter()
                            .copied()
                            .map(|fmt| (fmt, target_format_label(fmt)))
                            .collect();
                        sorted_formats.sort_by(|(_, a), (_, b)| {
                            a.to_ascii_lowercase()
                                .cmp(&b.to_ascii_lowercase())
                                .then_with(|| a.cmp(b))
                        });
                        for (fmt, label) in sorted_formats {
                            let already_configured = used_formats.contains(&fmt);
                            let view_click = view_sub.clone();
                            sub = sub.item(
                                PopupMenuItem::new(label)
                                    .disabled(already_configured)
                                    .on_click(move |_, window, cx| {
                                        if already_configured {
                                            return;
                                        }
                                        view_click.update(cx, |studio, cx| {
                                            studio.add_output_target(project_ix, fmt, window, cx);
                                        });
                                    }),
                            );
                        }
                        sub
                    },
                );
            }

            let view_config = view.clone();
            menu.separator().item(
                PopupMenuItem::new(t(keys::TREE_CTX_OPEN_CONFIG))
                    .icon(IconName::FileCog)
                    .on_click(move |_, window, cx| {
                        view_config.update(cx, |studio, cx| {
                            studio.open_project_config_file(project_ix, None, window, cx);
                        });
                    }),
            )
        }
        TreeNodeKind::OutputGroup {
            project_ix,
            group,
            target_ids,
        } => {
            let (_, locked) = project_flags(project_ix, cx);
            let view_remove = view.clone();
            menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_REMOVE_TARGET))
                    .icon(IconName::Trash)
                    .danger()
                    .disabled(locked || target_ids.is_empty())
                    .on_click(move |_, window, cx| {
                        let group = group.clone();
                        let target_ids = target_ids.clone();
                        view_remove.update(cx, |studio, cx| {
                            studio.open_remove_target_dialog(
                                project_ix, group, target_ids, window, cx,
                            );
                        });
                    }),
            )
        }
        TreeNodeKind::OutputFile {
            project_ix,
            target_ix,
            ..
        } => {
            let (_, locked) = project_flags(project_ix, cx);
            let target_info = view
                .read(cx)
                .model
                .projects
                .get(project_ix)
                .and_then(|p| p.report.as_ref())
                .and_then(|r| r.targets.get(target_ix))
                .map(|t| (t.target_id.clone(), target_format_label(t.format)));
            let Some((target_id, display_name)) = target_info else {
                let view_config = view.clone();
                return menu.item(
                    PopupMenuItem::new(t(keys::TREE_CTX_OPEN_CONFIG))
                        .icon(IconName::FileCog)
                        .on_click(move |_, window, cx| {
                            view_config.update(cx, |studio, cx| {
                                studio.open_project_config_file(project_ix, None, window, cx);
                            });
                        }),
                );
            };
            let view_remove = view.clone();
            menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_REMOVE_TARGET))
                    .icon(IconName::Trash)
                    .danger()
                    .disabled(locked)
                    .on_click(move |_, window, cx| {
                        let display_name = display_name.clone();
                        let target_id = target_id.clone();
                        view_remove.update(cx, |studio, cx| {
                            studio.open_remove_target_dialog(
                                project_ix,
                                display_name,
                                vec![target_id],
                                window,
                                cx,
                            );
                        });
                    }),
            )
        }
    }
}

fn descriptor_to_tree_item(desc: &TreeDescriptor) -> TreeItem {
    TreeItem::new(desc.id.clone(), desc.label.clone())
        .expanded(desc.expanded)
        .children(desc.children.iter().map(descriptor_to_tree_item))
}

fn status_icon_for(status: CompileStatus, cx: &App) -> Icon {
    match status {
        CompileStatus::NoProject => Icon::new(IconName::Circle)
            .size_3p5()
            .text_color(cx.theme().muted_foreground),
        CompileStatus::NeedsSetup => Icon::new(IconName::FileCog)
            .size_3p5()
            .text_color(cx.theme().info),
        CompileStatus::UpToDate => Icon::new(IconName::CircleCheck)
            .size_3p5()
            .text_color(cx.theme().success),
        CompileStatus::Dirty => Icon::new(IconName::CircleDot)
            .size_3p5()
            .text_color(cx.theme().info),
        CompileStatus::Compiling => Icon::new(IconName::LoaderCircle)
            .size_3p5()
            .text_color(cx.theme().primary),
        CompileStatus::Warnings(_) => Icon::new(IconName::TriangleAlert)
            .size_3p5()
            .text_color(cx.theme().warning),
        CompileStatus::Errors(_) => Icon::new(IconName::CircleX)
            .size_3p5()
            .text_color(cx.theme().danger),
    }
}

fn swatch_dot(hex: &str, cx: &App) -> impl IntoElement {
    let color = parse_hex_color(hex);
    div()
        .w(px(11.))
        .h(px(11.))
        .rounded(px(3.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(color)
}

fn text_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

fn parse_hex_color(hex: &str) -> Hsla {
    let trimmed = hex.trim_start_matches('#');
    if trimmed.len() >= 6
        && let Ok(val) = u32::from_str_radix(&trimmed[..6], 16)
    {
        return rgb(val).into();
    }
    rgb(0x888888).into()
}

/// Formats one 16-byte row for the virtualized binary hex viewer:
/// `(offset_hex, hex_octets, ascii_preview)`.
fn format_hex_row(offset: usize, chunk: &[u8]) -> (String, String, String) {
    let offset_str = format!("{offset:08X}");
    let mut hex = String::with_capacity(49);
    let mut ascii = String::with_capacity(16);

    for i in 0..16 {
        if i == 8 {
            hex.push(' ');
        }
        if let Some(&b) = chunk.get(i) {
            if i > 0 {
                hex.push(' ');
            }
            hex.push_str(&format!("{b:02X}"));
            ascii.push(if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '.'
            });
        } else {
            if i > 0 {
                hex.push(' ');
            }
            hex.push_str("  ");
            ascii.push(' ');
        }
    }

    (offset_str, hex, ascii)
}

/// Renders a read-only virtualized hex octet viewer (16 bytes per row) for binary outputs.
fn render_binary_hex_viewer(bytes: Arc<[u8]>, cx: &mut Context<PolyglotStudio>) -> AnyElement {
    let total_bytes = bytes.len();
    let row_count = total_bytes.div_ceil(16);
    let size_badge = tf(keys::EDITOR_BINARY_BYTES, &[("count", total_bytes.into())]);

    v_flex()
        .id("editor-output-binary-wrap")
        .accessibility_id("editor.output.binary")
        .aria_label(t(keys::EDITOR_BINARY_HEX_LABEL))
        .flex_1()
        .min_h_0()
        .size_full()
        .bg(cx.theme().background)
        .font_family(cx.theme().mono_font_family.clone())
        .child(
            h_flex()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().tab_bar)
                .items_center()
                .justify_between()
                .gap_4()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    h_flex()
                        .items_center()
                        .gap_4()
                        .child(div().w(px(72.)).child("OFFSET"))
                        .child(
                            div()
                                .w(px(368.))
                                .child("00 01 02 03 04 05 06 07  08 09 0A 0B 0C 0D 0E 0F"),
                        )
                        .child("ASCII"),
                )
                .child(Tag::secondary().small().child(size_badge)),
        )
        .child(
            uniform_list("editor-binary-hex-list", row_count, move |range, _, cx| {
                let muted = cx.theme().muted_foreground;
                let fg = cx.theme().foreground;
                let accent = cx.theme().accent_foreground;
                let stripe = cx.theme().tab_bar.opacity(0.45);
                range
                    .map(|row_ix| {
                        let offset = row_ix * 16;
                        let end = (offset + 16).min(bytes.len());
                        let (offset_str, hex_str, ascii_str) =
                            format_hex_row(offset, &bytes[offset..end]);
                        h_flex()
                            .id(("hex-row", row_ix))
                            .px_3()
                            .h(px(22.))
                            .items_center()
                            .gap_4()
                            .text_xs()
                            .when(row_ix % 2 == 1, |row| row.bg(stripe))
                            .child(div().w(px(72.)).text_color(muted).child(offset_str))
                            .child(div().w(px(368.)).text_color(fg).child(hex_str))
                            .child(div().text_color(accent).child(ascii_str))
                    })
                    .collect()
            })
            .flex_1()
            .size_full(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_hex_row_for_binary_plist_header() {
        let (offset, hex, ascii) = format_hex_row(0, b"bplist00\x00\x01\xff");
        assert_eq!(offset, "00000000");
        assert_eq!(hex, "62 70 6C 69 73 74 30 30  00 01 FF               ");
        assert_eq!(ascii, "bplist00...     ");
    }

    #[test]
    fn all_tree_context_menu_labels_resolve_non_empty() {
        let all_keys = [
            keys::TREE_CTX_OPEN_OVERVIEW,
            keys::TREE_CTX_OPEN_CONFIG,
            keys::TREE_CTX_OPEN_CONFIG_GUI,
            keys::TREE_CTX_OPEN_CONFIG_TOML,
            keys::TREE_CTX_BUILD_PROJECT,
            keys::TREE_CTX_BUILD_ALL_TARGETS,
            keys::TREE_CTX_NEW_FILE,
            keys::TREE_CTX_ADD_TARGET,
            keys::TREE_CTX_RENAME,
            keys::TREE_CTX_DELETE,
            keys::TREE_CTX_DELETE_LOCALE,
            keys::TREE_CTX_CLOSE_PROJECT,
            keys::TREE_CTX_CLOSE_WORKSPACE,
            keys::TREE_CTX_REMOVE_TARGET,
        ];
        for key in all_keys {
            let resolved = t(key);
            assert!(
                !resolved.trim().is_empty() && resolved != key,
                "context menu key {key} should resolve to localized text, got {resolved:?}"
            );
        }
    }
}
