use crate::ai::agent::{
    AgentEvent, TokenUsage, format_compact_tokens, format_exact_tokens, format_turn_duration,
    run_turn_for_target,
};
use crate::ai::keystore::{KeySource, KeyStore, build_genai_client};
use crate::ai::prompt::{
    AiPromptContext, ProjectContext, WorkspacePromptContext, build_auto_translate_project_prompt,
    build_auto_translate_workspace_prompt, system_prompt_for_scope,
};
use crate::ai::providers::{
    ProviderInfo, ProviderModels, all_configurable_providers, detect_available_providers,
    load_model_catalog, process_env, provider_label_from_spec,
};
use crate::ai::tools::{NamedProjectHandle, ProjectHandle, ToolTarget, ToolUiEffect};
use crate::app_menu::{
    AddLanguage, AddTarget, BuildProject, ClearRecentProjects, CloseProjectTab, CloseWindow,
    EnforceProtectedTerms, FocusSearch, ImportGlossary, ImportProject, MenuPanelVisibility,
    MinimizeWindow, NewGlossary, NewProject, NewSourceFile, NextProjectTab, OpenAbout, OpenProject,
    OpenRecentProject, OpenSandbox, OpenSettings, PrevProjectTab, RemoveStaleKeys, ShowProject,
    SyncMissingKeys, ToggleAiChatPanel, ToggleCommandPalette, ToggleDiagnosticsPanel, ToggleEditor,
    ToggleHistoryPanel, ToggleSidebar, ZoomWindow, abbreviate_home, set_app_menus_with_panels,
};
use crate::command_palette::{
    COMMAND_PALETTE_SHORTCUT, CommandPaletteEvent, CommandPaletteView, FOCUS_SEARCH_SHORTCUT,
    kbd_for_shortcut,
};
use crate::config_editor::{ConfigEditorEvent, ConfigEditorView, unique_target_id};
use crate::diagnostics_groups::{
    DiagnosticGroupKey, DiagnosticListRow, build_diagnostic_rows, format_locales_preview,
    grouped_diagnostic_counts,
};
use crate::glossary_view::{GlossaryScopeLocales, GlossaryView, GlossaryViewEvent};
use crate::glossary_wizard_modal::{GlossaryWizardEvent, GlossaryWizardModal};
use crate::highlighter::{PolyglotLanguage, polyglot_highlighter_factory};
use crate::history_panel::{HistoryPanelEvent, HistoryPanelView};
use crate::i18n::{keys, source_format_label, t, target_format_label, tf};
use crate::import_wizard_modal::{ImportWizardEvent, ImportWizardModal};
use crate::message_preview_modal::{MessagePreviewModal, MessagePreviewModalEvent};
use crate::project_action_modal::{
    ProjectActionKind, ProjectActionModal, ProjectActionModalEvent, ProjectOption,
    render_new_file_form_body, render_new_file_form_footer,
};
use crate::project_summary::{ProjectSummaryEvent, ProjectSummaryView, WorkspaceProjectSlice};
use crate::sandbox::{
    FALLBACK_SANDBOX_SIZE_BYTES, SandboxProgress, download_and_extract_sandbox,
    format_download_size, is_in_sandbox, probe_sandbox_size, sandbox_dir, sandbox_exists,
};
use crate::settings::{
    ConfigEditorMode, GuiSettings, SavedActiveDocument, SavedProjectSession, SavedWindowBounds,
    ThemePreference,
};
use crate::themes::ThemePalette;
use crate::toolbar_search::{
    FlatSearchRow, ScopedSearchHit, first_selectable_index, format_search_snippet,
    group_search_hits, icon_for_doc_type, step_selectable_index,
};
use crate::workspace_config_editor::{WorkspaceConfigEditorEvent, WorkspaceConfigEditorView};
use crate::workspace_model::{
    ActiveDocument, CompileStatus, OpenPathResult, TreeDescriptor, TreeNodeKind, WorkspaceModel,
    compile_and_write_async, create_empty_project,
};
use crate::{text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::base::{ElementExt as _, TestSupportExt as _};
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_kit::component::input::{
    Editor, EditorState, Escape as InputEscape, Input, InputEvent, InputState,
    Position as EditorPosition, Textarea, TextareaState,
};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::scroll::{ScrollableElement as _, ScrollableMask};
use gpui_kit::component::select::{
    Select, SelectDelegate, SelectEvent, SelectGroup, SelectItem, SelectState,
};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, InteractiveElementExt as _, Sizable as _,
    Size as ComponentSize, StyleSized as _, StyledExt as _, TitleBar, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, Hsla, Image,
    ImageFormat, InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListState,
    MouseButton, ParentElement as _, PathPromptOptions, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, deferred, div, img,
    list, px, rgb,
};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use polyglot_lib::{
    AndroidPluralStyle, GlossaryExchangeFormat, GlossaryKind, GlossaryScope, GlossaryTermUpsert,
    SUPPORTED_LOCALES, SearchDocType, Severity, SpanInfo, TargetConfig, TargetFormat,
    TranslationStore, seed_target_locale_from_source,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{error, info, warn};

const COMPILE_DEBOUNCE_MS: u64 = 250;
const SOURCE_SAVE_DEBOUNCE_MS: u64 = 300;
const AI_WATCH_GRACE_MS: u64 = 600;
const SESSION_SAVE_DEBOUNCE_MS: u64 = 300;
const DEFAULT_LEFT_SIDEBAR_WIDTH: f32 = 250.0;
const DEFAULT_AI_PANEL_WIDTH: f32 = 340.0;
const DEFAULT_HISTORY_PANEL_WIDTH: f32 = 320.0;
const DEFAULT_DIAGNOSTICS_HEIGHT: f32 = 200.0;
const PANEL_HEADER_HEIGHT_PX: f32 = 36.0;
const APP_ICON_PNG: &[u8] = include_bytes!("../../../icons/logo.png");

/// Serializable AI model item for loading deterministic AI panel state in tests.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, serde::Deserialize)]
pub struct AiModelFixture {
    /// Display name of the AI provider.
    pub provider_label: String,
    /// Model identifier shown in the picker.
    pub model: String,
    /// Namespaced `provider::model` specification string.
    pub spec: String,
}

/// Serializable AI provider group for loading deterministic AI panel state in tests.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, serde::Deserialize)]
pub struct AiModelGroupFixture {
    /// Section header label for the provider group.
    pub title: String,
    /// Models belonging to this provider group.
    pub items: Vec<AiModelFixture>,
}

/// Serializable chat entry for loading deterministic AI panel transcripts in tests.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AiChatEntryFixture {
    /// Message authored by the user.
    User {
        /// Prompt text submitted by the user.
        content: String,
    },
    /// Tool invocation card displayed in the chat transcript.
    ToolCall {
        /// Unique identifier for the tool call.
        call_id: String,
        /// Name of the invoked tool.
        name: String,
        /// Short summary of the tool invocation.
        summary: String,
        /// Execution status label such as `"running"`, `"done"` or `"error"`.
        #[serde(default)]
        status: String,
        /// Optional expanded detail output for the tool call.
        #[serde(default)]
        detail: Option<String>,
    },
    /// Response authored by the AI assistant.
    Assistant {
        /// Display name of the provider that generated the response.
        provider_label: String,
        /// Markdown response body.
        content: String,
    },
    /// Informational or error notice shown inline in the transcript.
    Notice {
        /// Whether this notice represents an error condition.
        #[serde(default)]
        is_error: bool,
        /// Notice message text.
        content: String,
    },
}

/// Serializable AI panel state (models + transcript) for isolated tests.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, serde::Deserialize)]
pub struct AiChatStateFixture {
    /// Currently selected `provider::model` specification string.
    pub selected_model: String,
    /// Provider groups populated in the model selector.
    pub groups: Vec<AiModelGroupFixture>,
    /// Chat transcript entries rendered in the AI panel.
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
        usage: Option<TokenUsage>,
        duration: Option<Duration>,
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

/// Window-scoped AI conversation & background turn state shared across all open projects
/// and workspaces in this window.
struct WindowAiSession {
    entries: Vec<ChatEntry>,
    history: Vec<genai::chat::ChatMessage>,
    draft_input: String,
    streaming: bool,
    dirty_uncompiled: bool,
    /// Canonical `polyglot.toml` paths targeted by the active (or most recently finished) AI turn.
    active_target_keys: Vec<PathBuf>,
    /// Process-wide RAII write lock preventing concurrent AI edits across windows.
    lock_guard: Option<crate::ProjectLockGuard>,
    task: Option<Task<()>>,
    /// Periodic UI tick task while streaming so elapsed turn/session durations stay live.
    timer_task: Option<Task<()>>,
    watch_mute_until: Option<Instant>,
    /// Cumulative token usage across all turns in the current window conversation.
    session_usage: TokenUsage,
    /// Cumulative wall-clock duration across all completed turns in the current conversation.
    session_duration: Duration,
    /// Token usage accumulated across all rounds of the currently running turn.
    current_turn_usage: TokenUsage,
    /// Start timestamp of the currently running turn.
    current_turn_started_at: Option<Instant>,
}

impl WindowAiSession {
    fn new() -> Self {
        Self {
            entries: vec![ChatEntry::Welcome],
            history: Vec::new(),
            draft_input: String::new(),
            streaming: false,
            dirty_uncompiled: false,
            active_target_keys: Vec::new(),
            lock_guard: None,
            task: None,
            timer_task: None,
            watch_mute_until: None,
            session_usage: TokenUsage::default(),
            session_duration: Duration::ZERO,
            current_turn_usage: TokenUsage::default(),
            current_turn_started_at: None,
        }
    }

    fn live_turn_elapsed(&self) -> Option<Duration> {
        self.streaming
            .then(|| self.current_turn_started_at.map(|s| s.elapsed()))
            .flatten()
    }

    fn live_session_duration(&self) -> Duration {
        self.session_duration
            .saturating_add(self.live_turn_elapsed().unwrap_or(Duration::ZERO))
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

/// Resolves all canonical `polyglot.toml` paths represented by `path` (the project config itself,
/// or the workspace config plus all member project configs).
fn manifest_config_keys(path: &Path) -> Vec<PathBuf> {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    match polyglot_lib::PolyglotManifest::load(&abs) {
        Ok(polyglot_lib::PolyglotManifest::Project(_)) => {
            let cfg = if abs.is_file() {
                abs
            } else {
                abs.join("polyglot.toml")
            };
            vec![canonical_config_key(&cfg)]
        }
        Ok(polyglot_lib::PolyglotManifest::Workspace(ws)) => {
            let mut keys = Vec::with_capacity(1 + ws.member_configs.len());
            keys.push(canonical_config_key(&ws.config_path));
            for member in &ws.member_configs {
                keys.push(canonical_config_key(member));
            }
            keys
        }
        Err(_) => Vec::new(),
    }
}

#[derive(Clone, Debug)]
struct DbSyncJob {
    project_key: PathBuf,
    project_name: String,
    root_dir: PathBuf,
    config: polyglot_lib::PolyglotConfig,
    workspace_root: Option<PathBuf>,
}

enum SandboxChannelMsg {
    Progress(SandboxProgress),
    Done {
        result: anyhow::Result<PathBuf>,
        force_reset: bool,
    },
}

#[derive(Clone, Debug, Default)]
struct DbSyncProgress {
    active: bool,
    completed: usize,
    total: usize,
    current_project: Option<String>,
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
    node_meta: HashMap<String, TreeNodeKind>,
    source_editor: Entity<EditorState>,
    output_editor: Entity<EditorState>,
    config_editor: Entity<ConfigEditorView>,
    workspace_config_editor: Entity<WorkspaceConfigEditorView>,
    editing_workspace_config: bool,
    project_summary: Entity<ProjectSummaryView>,
    command_palette: Entity<CommandPaletteView>,
    command_palette_open: bool,
    project_action_modal: Entity<ProjectActionModal>,
    project_action_modal_open: bool,
    message_preview_modal: Entity<MessagePreviewModal>,
    message_preview_modal_open: bool,
    import_wizard: Entity<ImportWizardModal>,
    import_wizard_open: bool,
    glossary_view: Entity<GlossaryView>,
    glossary_wizard: Entity<GlossaryWizardModal>,
    glossary_wizard_open: bool,
    history_panel: Entity<HistoryPanelView>,
    show_history: bool,
    history_panel_width: f32,
    history_selected_locales: HashMap<HistoryLocaleKey, String>,
    toolbar_search_input: Entity<InputState>,
    toolbar_search_focused: bool,
    toolbar_search_open: bool,
    toolbar_search_query: String,
    toolbar_search_rows: Vec<FlatSearchRow>,
    toolbar_search_selected_ix: Option<usize>,
    toolbar_search_list_state: ListState,
    toolbar_search_task: Option<Task<()>>,
    diagnostics_list_state: ListState,
    expanded_diagnostic_groups: HashSet<DiagnosticGroupKey>,
    last_synced_source_text: Option<(PathBuf, String)>,
    force_gui_config_paths: HashSet<PathBuf>,
    show_sidebar: bool,
    show_editor: bool,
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
    ai_chat_list_state: ListState,
    ai_keystore: Arc<KeyStore>,
    ai_client: genai::Client,
    ai_providers: Vec<ProviderInfo>,
    ai_models_loading: bool,
    ai_has_models: bool,
    model_select: Entity<SelectState<ModelSelectDelegate>>,
    selected_model: Option<String>,
    ai_session: WindowAiSession,
    settings_active_tab: usize,
    settings_expanded_provider: Option<&'static str>,
    settings_key_inputs: HashMap<&'static str, Entity<InputState>>,
    settings_provider_search: Option<Entity<InputState>>,
    settings_provider_search_sub: Option<Subscription>,
    settings_max_tool_rounds_input: Option<Entity<InputState>>,
    settings_max_tool_rounds_sub: Option<Subscription>,
    settings_key_error: Option<String>,
    file_dialog_error: Option<String>,
    file_dialog_sub: Option<Subscription>,
    tokio_rt: Arc<tokio::runtime::Runtime>,
    compile_tasks: HashMap<PathBuf, Task<()>>,
    build_all_task: Option<Task<()>>,
    model_load_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
    _watcher: Option<RecommendedWatcher>,
    db_path: Option<PathBuf>,
    db_known_present: bool,
    database_missing: bool,
    db_reinit_error: Option<String>,
    db_watch_task: Option<Task<()>>,
    _db_watcher: Option<RecommendedWatcher>,
    db_sync_queue: VecDeque<DbSyncJob>,
    db_sync_progress: DbSyncProgress,
    db_sync_task: Option<Task<()>>,
    history_refresh_task: Option<Task<()>>,
    history_load_more_task: Option<Task<()>>,
    history_revert_task: Option<Task<()>>,
    history_request_gen: u64,
    history_edited_only: bool,
    history_cursor: Option<HistoryPaginationCursor>,
    history_page_cache: Vec<CachedHistoryPage>,
    sandbox_progress: SandboxProgress,
    sandbox_download_bytes: Option<u64>,
    sandbox_task: Option<Task<()>>,
    _sandbox_size_task: Option<Task<()>>,
    last_self_save: Option<(PathBuf, Instant)>,
    pending_source_save: Option<(PathBuf, String, usize)>,
    source_save_task: Option<Task<()>>,
    window_id: u64,
    persist_empty_session: bool,
    _subscriptions: Vec<Subscription>,
}

impl PolyglotStudio {
    /// Creates a studio window, loads saved settings and restores the previous session alongside `initial_paths`.
    pub fn new(initial_paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = GuiSettings::load();
        let mut studio = Self::build_studio(settings, false, window, cx);
        studio.init_default_database_watcher(window, cx);
        studio.refresh_ai_models(window, cx);
        studio.restore_saved_session(initial_paths, window, cx);
        studio.probe_sandbox_download_size(window, cx);
        studio.sync_window_title_and_menus(window, cx);
        studio
    }

    /// Creates a fresh empty studio window (starting on the launch screen without restoring
    /// previous session tabs or overwriting the primary window's saved session if closed empty).
    pub fn new_empty_window(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = GuiSettings::load();
        let mut studio = Self::build_studio(settings, false, window, cx);
        studio.persist_empty_session = false;
        studio.hide_all_panels_for_launch();
        studio.init_default_database_watcher(window, cx);
        studio.refresh_ai_models(window, cx);
        studio.sync_window_title_and_menus(window, cx);
        studio
    }

    /// Creates an isolated empty studio window starting on the launch screen with all panels hidden.
    #[cfg(debug_assertions)]
    pub fn new_isolated_empty_window(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut studio =
            Self::new_isolated_with_settings(GuiSettings::default(), Vec::new(), window, cx);
        studio.hide_all_panels_for_launch();
        studio.sync_window_title_and_menus(window, cx);
        studio
    }

    /// Creates an isolated studio window with default settings and persistence disabled for tests.
    #[cfg(debug_assertions)]
    pub fn new_isolated(
        initial_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_isolated_with_settings(GuiSettings::default(), initial_paths, window, cx)
    }

    /// Creates an isolated studio window using custom `settings` with persistence disabled for tests.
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

    /// Returns the number of currently open projects in this window.
    pub fn open_project_count(&self) -> usize {
        self.model.projects.len()
    }

    /// Returns whether the command palette modal is currently open.
    pub fn is_command_palette_open(&self) -> bool {
        self.command_palette_open
    }

    /// Returns whether the project action modal is currently open.
    pub fn is_project_action_modal_open(&self) -> bool {
        self.project_action_modal_open
    }

    /// Returns whether the project action modal is currently on its project selection step.
    pub fn is_project_action_modal_selecting_project(&self, cx: &App) -> bool {
        self.project_action_modal.read(cx).is_selecting_project()
    }

    /// Returns whether the message preview modal is currently open.
    pub fn is_message_preview_modal_open(&self) -> bool {
        self.message_preview_modal_open
    }

    /// Returns a handle to the message preview modal entity.
    pub fn message_preview_modal(&self) -> Entity<MessagePreviewModal> {
        self.message_preview_modal.clone()
    }

    /// Returns whether the import wizard modal is currently open.
    pub fn is_import_wizard_open(&self) -> bool {
        self.import_wizard_open
    }

    /// Returns a handle to the import wizard modal entity.
    pub fn import_wizard(&self) -> Entity<ImportWizardModal> {
        self.import_wizard.clone()
    }

    /// Returns whether the left project tree sidebar is currently visible.
    pub fn is_sidebar_visible(&self) -> bool {
        self.show_sidebar
    }

    /// Returns whether the center editor pane is currently visible.
    pub fn is_editor_visible(&self) -> bool {
        self.show_editor
    }

    /// Returns whether all workspace panels are currently hidden (showing the launch view).
    pub fn all_panels_hidden(&self) -> bool {
        !self.show_sidebar
            && !self.show_editor
            && !self.show_diagnostics
            && !self.show_history
            && !self.show_ai_chat
    }

    /// Returns whether the diagnostics panel is currently visible.
    pub fn is_diagnostics_visible(&self) -> bool {
        self.show_diagnostics
    }

    /// Returns the diagnostics for the currently active project.
    pub fn active_diagnostics(&self) -> Vec<polyglot_lib::CompilerDiagnostic> {
        self.model.active_diagnostics()
    }

    /// Toggles expansion of a grouped diagnostic row in the Diagnostics panel.
    pub fn toggle_diagnostic_group(&mut self, key: DiagnosticGroupKey, cx: &mut Context<Self>) {
        if !self.expanded_diagnostic_groups.remove(&key) {
            self.expanded_diagnostic_groups.insert(key);
        }
        cx.notify();
    }

    /// Returns whether the given diagnostic group is currently expanded.
    pub fn is_diagnostic_group_expanded(&self, key: &DiagnosticGroupKey) -> bool {
        self.expanded_diagnostic_groups.contains(key)
    }

    /// Returns the currently open file path in the active project editor, if any.
    pub fn active_file(&self) -> Option<&Path> {
        self.model.active_file().map(PathBuf::as_path)
    }

    /// Returns the History & Time Travel sidebar entity.
    pub fn history_panel(&self) -> Entity<HistoryPanelView> {
        self.history_panel.clone()
    }

    /// Returns whether the History & Time Travel panel is currently visible.
    pub fn is_history_visible(&self) -> bool {
        self.show_history
    }

    /// Returns whether the AI assistant chat panel is currently visible.
    pub fn is_ai_chat_visible(&self) -> bool {
        self.show_ai_chat
    }

    /// Returns the logical scroll top `(item_index, offset_px)` of the AI chat list.
    pub fn ai_chat_scroll_top(&self) -> (usize, f32) {
        let off = self.ai_chat_list_state.logical_scroll_top();
        (off.item_ix, f32::from(off.offset_in_item))
    }

    /// Returns the logical scroll top `(item_index, offset_px)` of the toolbar search results list.
    pub fn toolbar_search_scroll_top(&self) -> (usize, f32) {
        let off = self.toolbar_search_list_state.logical_scroll_top();
        (off.item_ix, f32::from(off.offset_in_item))
    }

    /// Returns whether a background translation database sync job is currently active.
    pub fn is_db_syncing(&self) -> bool {
        self.db_sync_progress.active
    }

    /// Returns whether newly added languages are configured to auto-translate via AI.
    pub fn auto_translate_new_language(&self) -> bool {
        self.settings.auto_translate_new_language
    }

    /// Returns the most recent user prompt in the active AI chat session, if any.
    pub fn last_ai_user_prompt(&self) -> Option<&str> {
        self.active_ai_session()
            .entries
            .iter()
            .rev()
            .find_map(|e| match e {
                ChatEntry::User { content } => Some(content.as_str()),
                _ => None,
            })
    }

    /// Returns the identifier of the command most recently selected in the command palette.
    pub fn last_selected_command_id(&self, cx: &App) -> Option<&'static str> {
        self.command_palette.read(cx).last_selected_command_id()
    }

    /// Returns the number of commands currently matching the command palette filter.
    pub fn command_palette_filtered_count(&self, cx: &App) -> usize {
        self.command_palette.read(cx).filtered_count()
    }

    /// Opens or closes the command palette modal.
    pub fn toggle_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette_open {
            self.close_command_palette(window, cx);
        } else {
            self.project_action_modal_open = false;
            self.message_preview_modal_open = false;
            self.import_wizard_open = false;
            self.command_palette_open = true;
            let palette_ctx = crate::command_palette::CommandPaletteContext {
                ai_available: self.is_ai_assistant_available(),
                can_enforce_protected: self.has_enforceable_protected_terms(),
                can_sync_keys: self.has_syncable_keys(),
                can_remove_stale_keys: self.has_stale_keys(),
                can_format_files: self.has_formattable_projects(),
            };
            self.command_palette.update(cx, |palette, cx| {
                palette.open(palette_ctx, window, cx);
            });
            cx.notify();
        }
    }

    fn is_ai_assistant_available(&self) -> bool {
        self.ai_has_models && self.selected_model.is_some()
    }

    fn has_stale_keys(&self) -> bool {
        self.model.projects.iter().any(|proj| {
            proj.is_configured
                && !proj.is_missing
                && !self.is_project_ai_running(&proj.config_path)
                && proj
                    .status_summary
                    .as_ref()
                    .is_some_and(|s| !s.stale_keys_stats().is_empty())
        })
    }

    fn has_formattable_projects(&self) -> bool {
        self.model.projects.iter().any(|proj| {
            proj.is_configured && !proj.is_missing && !self.is_project_ai_running(&proj.config_path)
        })
    }

    fn has_enforceable_protected_terms(&self) -> bool {
        self.model.projects.iter().any(|proj| {
            proj.is_configured
                && !proj.is_missing
                && !self.is_project_ai_running(&proj.config_path)
                && proj
                    .status_summary
                    .as_ref()
                    .is_some_and(|s| !s.enforceable_protected_stats().is_empty())
        })
    }

    fn has_syncable_keys(&self) -> bool {
        self.model.projects.iter().any(|proj| {
            proj.is_configured
                && !proj.is_missing
                && !self.is_project_ai_running(&proj.config_path)
                && proj
                    .status_summary
                    .as_ref()
                    .is_some_and(|s| !s.sync_keys_stats().is_empty())
        })
    }

    fn submit_ai_quick_prompt(
        &mut self,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_ai_assistant_available() || !self.has_active_ai_scope() {
            return;
        }
        if !self.show_ai_chat {
            self.set_ai_chat_visible(true, cx);
        }
        if self.ai_session.streaming {
            return;
        }
        self.start_ai_turn(prompt, window, cx);
    }

    fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.command_palette_open {
            return;
        }
        self.command_palette_open = false;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Focuses the toolbar search input and reopens results if a non-empty query is present.
    pub fn focus_toolbar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toolbar_search_focused = true;
        if !self.toolbar_search_query.trim().is_empty() {
            self.toolbar_search_open = true;
            self.schedule_toolbar_search(cx);
        }
        self.toolbar_search_input.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Synchronously indexes the open projects in an in-memory FTS5 store, populates the
    /// toolbar search query and opens the floating results dropdown.
    ///
    /// Intended for headless screenshot capture and deterministic UI tests where the user's
    /// default SQLite store should not be touched.
    pub fn open_toolbar_search_with_query(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = query.trim().to_string();
        self.toolbar_search_input.update(cx, |input, cx| {
            input.set_value(&trimmed, window, cx);
        });
        self.toolbar_search_query = trimmed.clone();
        self.toolbar_search_focused = true;
        self.toolbar_search_open = !trimmed.is_empty();
        // Cancel any debounced search task scheduled by `InputEvent::Change`.
        self.toolbar_search_task = None;

        let mut all_hits = Vec::new();
        if !trimmed.is_empty()
            && let Ok(mut store) = TranslationStore::open_in_memory()
        {
            for (project_ix, project) in self.model.projects.iter().enumerate() {
                if !project.is_configured || project.is_missing {
                    continue;
                }
                let Ok(report) = store.sync_project_from_disk(&project.root_dir, &project.config)
                else {
                    continue;
                };
                let Ok(hits) = store.search_project(report.project_id, &trimmed, None, None, 40)
                else {
                    continue;
                };
                let project_name = &project.config.project.name;
                all_hits.extend(hits.into_iter().map(|hit| ScopedSearchHit {
                    project_ix,
                    project_name: project_name.clone(),
                    hit,
                }));
            }
        }
        all_hits.sort_by(|a, b| {
            a.hit
                .rank
                .partial_cmp(&b.hit.rank)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.hit.entry_key.cmp(&b.hit.entry_key))
        });
        all_hits.truncate(60);
        let rows = group_search_hits(all_hits);
        self.toolbar_search_selected_ix = first_selectable_index(&rows);
        self.toolbar_search_rows = rows;
        self.toolbar_search_list_state
            .reset(self.toolbar_search_rows.len());
        cx.notify();
    }

    fn close_toolbar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toolbar_search_open = false;
        self.toolbar_search_focused = false;
        self.toolbar_search_task = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn clear_toolbar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toolbar_search_query.clear();
        self.toolbar_search_rows.clear();
        self.toolbar_search_list_state.reset(0);
        self.toolbar_search_selected_ix = None;
        self.toolbar_search_open = false;
        self.toolbar_search_task = None;
        self.toolbar_search_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    fn on_toolbar_search_input_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Focus => {
                self.toolbar_search_focused = true;
                if !self.toolbar_search_query.trim().is_empty() {
                    self.toolbar_search_open = true;
                    self.schedule_toolbar_search(cx);
                }
                cx.notify();
            }
            InputEvent::Blur => {
                self.toolbar_search_focused = false;
                self.toolbar_search_open = false;
                cx.notify();
            }
            InputEvent::Change => {
                let query = state.read(cx).value().to_string();
                self.toolbar_search_query = query.clone();
                if query.trim().is_empty() {
                    self.toolbar_search_open = false;
                    self.toolbar_search_rows.clear();
                    self.toolbar_search_list_state.reset(0);
                    self.toolbar_search_selected_ix = None;
                    self.toolbar_search_task = None;
                } else {
                    self.toolbar_search_open = true;
                    self.schedule_toolbar_search(cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                self.activate_selected_toolbar_search_hit(window, cx);
            }
        }
    }

    fn on_toolbar_search_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "down" => {
                if self.toolbar_search_open && !self.toolbar_search_rows.is_empty() {
                    self.toolbar_search_selected_ix = step_selectable_index(
                        &self.toolbar_search_rows,
                        self.toolbar_search_selected_ix,
                        1,
                    );
                    if let Some(ix) = self.toolbar_search_selected_ix {
                        self.toolbar_search_list_state.scroll_to_reveal_item(ix);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            "up" => {
                if self.toolbar_search_open && !self.toolbar_search_rows.is_empty() {
                    self.toolbar_search_selected_ix = step_selectable_index(
                        &self.toolbar_search_rows,
                        self.toolbar_search_selected_ix,
                        -1,
                    );
                    if let Some(ix) = self.toolbar_search_selected_ix {
                        self.toolbar_search_list_state.scroll_to_reveal_item(ix);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            "escape" => {
                self.close_toolbar_search(window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn schedule_toolbar_search(&mut self, cx: &mut Context<Self>) {
        let query = self.toolbar_search_query.trim().to_string();
        if query.is_empty() {
            return;
        }
        let targets: Vec<(usize, String, PathBuf)> = self
            .model
            .projects
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_configured && !p.is_missing)
            .map(|(ix, p)| (ix, p.config.project.name.clone(), p.root_dir.clone()))
            .collect();

        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(70))
                .await;
            let q = query.clone();
            let rows = cx
                .background_executor()
                .spawn(async move { run_toolbar_fts_search(&q, &targets) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.toolbar_search_query.trim() != query {
                    return;
                }
                this.toolbar_search_selected_ix = first_selectable_index(&rows);
                this.toolbar_search_rows = rows;
                this.toolbar_search_list_state
                    .reset(this.toolbar_search_rows.len());
                cx.notify();
            });
        });
        self.toolbar_search_task = Some(task);
    }

    fn activate_selected_toolbar_search_hit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self
            .toolbar_search_selected_ix
            .and_then(|ix| self.toolbar_search_rows.get(ix))
            .and_then(|row| match row {
                FlatSearchRow::Hit { item, .. } => Some(item.clone()),
                FlatSearchRow::GroupHeader { .. } => None,
            });
        if let Some(hit) = selected {
            self.jump_to_search_hit(&hit, window, cx);
        }
    }

    fn jump_to_search_hit(
        &mut self,
        scoped: &ScopedSearchHit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toolbar_search_open = false;
        self.toolbar_search_focused = false;
        self.toolbar_search_task = None;

        if let Some(glossary_id) = &scoped.hit.glossary_id {
            let term_id = scoped
                .hit
                .source_ref
                .strip_prefix(&format!("glossary:{glossary_id}:"));
            self.model.select_project(scoped.project_ix);
            self.open_glossary_document(scoped.project_ix, glossary_id, cx);
            self.glossary_view.update(cx, |view, cx| {
                view.scroll_to_term(term_id, &scoped.hit.entry_key, window, cx);
            });
            self.sync_window_title_and_menus(window, cx);
            cx.notify();
            return;
        }

        if self.model.active_project_ix != Some(scoped.project_ix)
            || self.model.active_workspace_summary_ix.is_some()
        {
            self.model.select_project(scoped.project_ix);
            self.activate_project_ui(scoped.project_ix, window, cx);
        }

        let span = SpanInfo {
            file: scoped.hit.file_path.clone(),
            line: scoped.hit.line,
            column: Some(1),
            byte_range: None,
        };
        self.jump_to_span(&span, window, cx);
        self.source_editor.update(cx, |ed, cx| {
            ed.focus(window, cx);
        });
        cx.notify();
    }

    fn add_message_to_protected_glossary(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        source_preview: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let proj = project_ix
            .and_then(|ix| self.model.projects.get(ix))
            .or_else(|| self.model.active_project());
        let Some(proj) = proj else {
            return;
        };
        let term = if !source_preview.trim().is_empty() {
            source_preview.trim()
        } else {
            key.trim()
        };
        if term.is_empty() {
            return;
        }
        let Ok(mut store) = TranslationStore::open_default() else {
            return;
        };
        let Ok(project_record) = store.sync_project_config(&proj.root_dir, &proj.config) else {
            return;
        };
        let glossaries = store
            .list_glossaries_for_project(project_record.id)
            .unwrap_or_default();
        let existing = glossaries
            .iter()
            .find(|g| g.kind == GlossaryKind::Protected && !g.is_global)
            .or_else(|| {
                glossaries
                    .iter()
                    .find(|g| g.kind == GlossaryKind::Protected)
            })
            .cloned();
        let glossary = match existing {
            Some(g) => g,
            None => match store.create_glossary(
                &t(keys::GLOSSARY_KIND_PROTECTED),
                GlossaryKind::Protected,
                &proj.config.project.source_locale,
                None,
                false,
                Some(project_record.id),
            ) {
                Ok(g) => g,
                Err(err) => {
                    warn!(error = %err, "failed to create Protected Terms glossary");
                    return;
                }
            },
        };
        let upsert = GlossaryTermUpsert {
            term: term.to_string(),
            case_sensitive: true,
            exact_match: true,
            notes: Some(format!("Source message: {key}")),
            ..GlossaryTermUpsert::default()
        };
        if let Err(err) = store.upsert_glossary_terms(&glossary.id, &[upsert], None) {
            warn!(error = %err, term, "failed to add term to Protected Terms glossary");
            return;
        }
        self.refresh_tree(cx);
        self.refresh_statuses_for_glossary_change(window, cx);
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_GLOSSARY_TERM_ADDED,
                &[
                    ("term", term.into()),
                    ("glossary", glossary.name.as_str().into()),
                ],
            )),
            cx,
        );
        cx.notify();
    }

    fn workspace_root_for_project(&self, project_ix: usize) -> Option<PathBuf> {
        let proj = self.model.projects.get(project_ix)?;
        let canon_proj = canonical_config_key(&proj.root_dir);
        self.model
            .workspaces
            .iter()
            .find(|ws| canon_proj.starts_with(canonical_config_key(&ws.root_dir)))
            .map(|ws| ws.root_dir.clone())
    }

    fn first_project_ix_in_workspace(&self, workspace_ix: usize) -> Option<usize> {
        let ws = self.model.workspaces.get(workspace_ix)?;
        let canon_ws = canonical_config_key(&ws.root_dir);
        self.model
            .projects
            .iter()
            .position(|p| canonical_config_key(&p.root_dir).starts_with(&canon_ws))
    }

    fn glossary_scope_locales(
        &self,
        project_ix: Option<usize>,
        ws_root: Option<&Path>,
    ) -> GlossaryScopeLocales {
        let project = project_ix
            .and_then(|ix| self.model.projects.get(ix))
            .map(|p| p.config.project.locales.clone())
            .unwrap_or_default();

        let workspace = if let Some(ws) = ws_root {
            let canon_ws = canonical_config_key(ws);
            self.model
                .projects
                .iter()
                .filter(|p| canonical_config_key(&p.root_dir).starts_with(&canon_ws))
                .flat_map(|p| p.config.project.locales.iter().cloned())
                .collect()
        } else {
            Vec::new()
        };

        let global = self
            .model
            .projects
            .iter()
            .flat_map(|p| p.config.project.locales.iter().cloned())
            .collect();

        GlossaryScopeLocales {
            project,
            workspace,
            global,
        }
    }

    fn load_glossary_into_view(
        &self,
        project_ix: usize,
        glossary_id: &str,
        cx: &mut Context<Self>,
    ) {
        let root = self
            .model
            .projects
            .get(project_ix)
            .map(|p| p.root_dir.clone());
        let ws_root = self.workspace_root_for_project(project_ix);
        let scope_locales = self.glossary_scope_locales(Some(project_ix), ws_root.as_deref());
        if root.is_some() || ws_root.is_some() {
            self.glossary_view.update(cx, |view, cx| {
                view.load_glossary(root, ws_root, scope_locales, glossary_id, cx);
            });
        }
    }

    fn open_glossary_document(
        &mut self,
        project_ix: usize,
        glossary_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.ensure_editor_visible(cx);
        self.model.clear_workspace_summary();
        let ws_root = self.workspace_root_for_project(project_ix);
        let scope_locales = self.glossary_scope_locales(Some(project_ix), ws_root.as_deref());
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            proj.active_doc = Some(ActiveDocument::Glossary {
                glossary_id: glossary_id.to_string(),
            });
            let root = proj.root_dir.clone();
            self.glossary_view.update(cx, |view, cx| {
                view.load_glossary(Some(root), ws_root, scope_locales, glossary_id, cx);
            });
        }
        self.sync_tree_selection_to_active_doc(cx);
        cx.notify();
    }

    /// Opens the glossary editor populated with an in-memory glossary fixture for the active
    /// project without touching the user's default SQLite store.
    pub fn open_glossary_fixture(
        &mut self,
        glossary: polyglot_lib::GlossaryRecord,
        terms: Vec<polyglot_lib::GlossaryTermRecord>,
        cx: &mut Context<Self>,
    ) {
        self.model.clear_workspace_summary();
        let Some(project_ix) = self.model.active_project_ix else {
            return;
        };
        let ws_root = self.workspace_root_for_project(project_ix);
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            proj.active_doc = Some(ActiveDocument::Glossary {
                glossary_id: glossary.id.clone(),
            });
            let root = proj.root_dir.clone();
            self.glossary_view.update(cx, |view, cx| {
                view.load_fixture(Some(root), ws_root, glossary, terms, cx);
            });
        }
        self.sync_tree_selection_to_active_doc(cx);
        cx.notify();
    }

    fn open_workspace_glossary_document(
        &mut self,
        workspace_ix: usize,
        glossary_id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(proj_ix) = self.first_project_ix_in_workspace(workspace_ix) {
            self.model.select_project(proj_ix);
            self.open_glossary_document(proj_ix, glossary_id, cx);
        } else if let Some(ws_root) = self
            .model
            .workspaces
            .get(workspace_ix)
            .map(|ws| ws.root_dir.clone())
        {
            self.ensure_editor_visible(cx);
            self.model.clear_workspace_summary();
            let scope_locales = self.glossary_scope_locales(None, Some(&ws_root));
            self.glossary_view.update(cx, |view, cx| {
                view.load_glossary(None, Some(ws_root), scope_locales, glossary_id, cx);
            });
            cx.notify();
        }
    }

    fn open_glossary_wizard(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_glossary_wizard_with_scope(project_ix, GlossaryScope::Project, window, cx);
    }

    fn open_glossary_wizard_with_scope(
        &mut self,
        project_ix: usize,
        default_scope: GlossaryScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        let root = proj.root_dir.clone();
        let ws_root = self.workspace_root_for_project(project_ix);
        let src_locale = proj.config.project.source_locale.clone();
        self.glossary_wizard_open = true;
        self.glossary_wizard.update(cx, |wiz, cx| {
            wiz.open_for_project(root, ws_root, default_scope, src_locale, window, cx);
        });
        cx.notify();
    }

    fn on_glossary_wizard_event(
        &mut self,
        _wizard: &Entity<GlossaryWizardModal>,
        event: &GlossaryWizardEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GlossaryWizardEvent::Closed => {
                self.glossary_wizard_open = false;
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            GlossaryWizardEvent::Created {
                project_root,
                glossary_id,
            } => {
                self.glossary_wizard_open = false;
                self.refresh_tree(cx);
                if let Some(ix) = self
                    .model
                    .projects
                    .iter()
                    .position(|p| &p.root_dir == project_root)
                {
                    self.open_glossary_document(ix, glossary_id, cx);
                }
                cx.notify();
            }
        }
    }

    fn on_glossary_view_event(
        &mut self,
        _view: &Entity<GlossaryView>,
        event: &GlossaryViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GlossaryViewEvent::GlossariesChanged => {
                self.refresh_tree(cx);
                self.refresh_statuses_for_glossary_change(window, cx);
                self.invalidate_history_cache();
                self.schedule_history_refresh(HistoryRefreshReason::DataChanged, cx);
                cx.notify();
            }
            GlossaryViewEvent::RequestNewGlossary => {
                if let Some(ix) = self.model.active_project_ix {
                    self.open_glossary_wizard(ix, window, cx);
                }
            }
        }
    }

    fn refresh_statuses_for_glossary_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_persist_disabled() || self.database_missing {
            return;
        }
        let targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)> = self
            .model
            .projects
            .iter()
            .filter(|p| p.is_configured && !p.is_missing)
            .map(|p| {
                (
                    canonical_config_key(&p.config_path),
                    p.root_dir.clone(),
                    p.config.clone(),
                )
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        let db_path = self.db_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let updated = cx
                .background_spawn(async move {
                    recompute_statuses_with_protected(db_path.as_deref(), targets)
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.apply_refreshed_statuses(updated, window, cx);
            });
        })
        .detach();
    }

    fn apply_refreshed_statuses(
        &mut self,
        updated: Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (key, status) in updated {
            self.model.status_cache.insert(key.clone(), status.clone());
            if let Some(ix) = self.project_index_by_key(&key)
                && let Some(proj) = self.model.projects.get_mut(ix)
            {
                proj.status_summary = Some(status);
            }
        }
        if let Some(ws_ix) = self.model.active_workspace_summary_ix {
            self.sync_workspace_summary_view(ws_ix, false, window, cx);
        } else {
            self.sync_project_summary_view(false, window, cx);
        }
        cx.notify();
    }

    fn prompt_import_glossary(&mut self, cx: &mut Context<Self>) {
        let Some(proj) = self.model.active_project() else {
            return;
        };
        let root = proj.root_dir.clone();
        let src_locale = proj.config.project.source_locale.clone();
        let proj_ix = self.model.active_project_ix.unwrap_or(0);
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(file) = paths.into_iter().next() else {
                return;
            };
            let imported = cx
                .background_executor()
                .spawn(async move {
                    let mut store = TranslationStore::open_default().ok()?;
                    let pid = store
                        .get_project_by_root(&root)
                        .ok()
                        .flatten()
                        .map(|p| p.id);
                    store
                        .import_glossary_file(&file, pid, &src_locale, None, None, false)
                        .ok()
                })
                .await;
            if let Some((glossary, _)) = imported {
                let _ = this.update(cx, |this, cx| {
                    this.refresh_tree(cx);
                    this.open_glossary_document(proj_ix, &glossary.id, cx);
                });
            }
        })
        .detach();
    }

    fn prompt_export_glossary_by_id(&mut self, glossary_id: String, cx: &mut Context<Self>) {
        let name = TranslationStore::open_default()
            .ok()
            .and_then(|store| store.get_glossary(&glossary_id).ok().flatten())
            .map(|g| g.name)
            .unwrap_or_else(|| "glossary".to_string());
        self.prompt_export_glossary(glossary_id, name, cx);
    }

    fn confirm_delete_glossary(
        &mut self,
        glossary_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = TranslationStore::open_default()
            .ok()
            .and_then(|store| store.get_glossary(&glossary_id).ok().flatten())
            .map(|g| g.name)
            .unwrap_or_else(|| "Glossary".to_string());
        let body = tf(
            keys::DIALOG_DELETE_GLOSSARY_BODY,
            &[("name", name.as_str().into())],
        );
        let studio_entity = cx.entity().clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let studio_delete = studio_entity.clone();
            let id_delete = glossary_id.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_GLOSSARY_TITLE))
                .w(px(440.))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(body.clone()),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(with_tooltip(
                            "delete-glossary-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-glossary-cancel-btn")
                                .accessibility_id("dialog.delete-glossary.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-glossary-confirm-tip",
                            t(keys::GLOSSARY_DELETE_BTN),
                            Button::new("delete-glossary-confirm-btn")
                                .accessibility_id("dialog.delete-glossary.confirm")
                                .accessibility_label(t(keys::GLOSSARY_DELETE_BTN))
                                .small()
                                .danger()
                                .label(t(keys::GLOSSARY_DELETE_BTN))
                                .on_click(move |_, window, cx| {
                                    studio_delete.update(cx, |this, cx| {
                                        this.delete_glossary_by_id(&id_delete, window, cx);
                                    });
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }

    fn delete_glossary_by_id(
        &mut self,
        glossary_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(store) = TranslationStore::open_default() {
            let _ = store.delete_glossary(glossary_id);
        }
        for proj in &mut self.model.projects {
            if matches!(
                proj.active_doc.as_ref(),
                Some(ActiveDocument::Glossary { glossary_id: id }) if id == glossary_id
            ) {
                proj.active_doc = Some(ActiveDocument::ProjectSummary);
            }
        }
        self.glossary_view.update(cx, |view, cx| {
            view.clear_if_matching(glossary_id, cx);
        });
        self.refresh_tree(cx);
        self.refresh_statuses_for_glossary_change(window, cx);
        cx.notify();
    }

    fn prompt_export_glossary(
        &mut self,
        glossary_id: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let default_dir = self
            .model
            .active_project()
            .map(|p| p.root_dir.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        let safe_name: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let suggested = format!("{safe_name}.tbx");
        let receiver = cx.prompt_for_new_path(&default_dir, Some(&suggested));
        cx.spawn(async move |_this, cx| {
            let Ok(Ok(Some(dest))) = receiver.await else {
                return;
            };
            let _ = cx
                .background_executor()
                .spawn(async move {
                    let fmt = GlossaryExchangeFormat::from_path(&dest)
                        .unwrap_or(GlossaryExchangeFormat::Tbx);
                    let store = TranslationStore::open_default().ok()?;
                    let content = store.export_glossary(&glossary_id, fmt).ok()?;
                    std::fs::write(&dest, content).ok()
                })
                .await;
        })
        .detach();
    }

    fn build_project_option(&self, ix: usize, indent_level: u8) -> Option<ProjectOption> {
        let proj = self.model.projects.get(ix)?;
        Some(ProjectOption {
            project_ix: ix,
            workspace_ix: None,
            indent_level,
            display_name: if !proj.draft.project.name.trim().is_empty() {
                proj.draft.project.name.clone()
            } else {
                proj.root_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| proj.root_dir.display().to_string())
            },
            source_locale: proj.draft.project.source_locale.clone().unwrap_or_default(),
            is_configured: proj.is_configured,
            is_locked: self.is_project_ai_running(&proj.config_path),
            source_ext: self
                .model
                .project_source_extension(ix)
                .unwrap_or("mf2")
                .to_string(),
            used_targets: proj.draft.targets.iter().map(|t| t.format).collect(),
            used_locales: project_used_locales(proj),
            enforceable_protected: proj
                .status_summary
                .as_ref()
                .map(polyglot_lib::ProjectStatusSummary::enforceable_protected_stats)
                .unwrap_or_default(),
            sync_keys: proj
                .status_summary
                .as_ref()
                .map(polyglot_lib::ProjectStatusSummary::sync_keys_stats)
                .unwrap_or_default(),
            stale_keys: proj
                .status_summary
                .as_ref()
                .map(polyglot_lib::ProjectStatusSummary::stale_keys_stats)
                .unwrap_or_default(),
            extra_key_samples: proj
                .status_summary
                .as_ref()
                .map(|s| collect_extra_key_samples(std::iter::once(s), 5))
                .unwrap_or_default(),
        })
    }

    fn build_workspace_option(&self, workspace_ix: usize) -> Option<ProjectOption> {
        let ws = self.model.workspaces.get(workspace_ix)?;
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);
        let mut common_locales: Option<HashSet<String>> = None;
        let mut member_summaries = Vec::new();
        let mut any_configured = false;
        let mut any_unlocked_configured = false;

        for proj_ix in member_indices {
            let Some(proj) = self.model.projects.get(proj_ix) else {
                continue;
            };
            if !proj.is_configured {
                continue;
            }
            any_configured = true;
            if self.is_project_ai_running(&proj.config_path) {
                continue;
            }
            any_unlocked_configured = true;
            if let Some(summary) = proj.status_summary.as_ref() {
                member_summaries.push(summary);
            }
            let set = project_used_locales(proj);
            common_locales = Some(match common_locales {
                Some(prev) => prev.intersection(&set).cloned().collect(),
                None => set,
            });
        }

        Some(ProjectOption {
            project_ix: 0,
            workspace_ix: Some(workspace_ix),
            indent_level: 0,
            display_name: ws.name.clone(),
            source_locale: String::new(),
            is_configured: any_configured,
            is_locked: any_configured && !any_unlocked_configured,
            source_ext: String::new(),
            used_targets: HashSet::new(),
            used_locales: common_locales.unwrap_or_default(),
            enforceable_protected: polyglot_lib::enforceable_protected_stats_for_summaries(
                member_summaries.iter().copied(),
            ),
            sync_keys: polyglot_lib::sync_keys_stats_for_summaries(
                member_summaries.iter().copied(),
            ),
            stale_keys: polyglot_lib::stale_keys_stats_for_summaries(
                member_summaries.iter().copied(),
            ),
            extra_key_samples: collect_extra_key_samples(member_summaries, 5),
        })
    }

    fn build_add_language_tree_options(&self) -> Vec<ProjectOption> {
        let mut options = Vec::new();
        let mut claimed_projects = HashSet::new();

        for workspace_ix in 0..self.model.workspaces.len() {
            let member_indices: Vec<usize> = self
                .model
                .workspace_member_project_indices(workspace_ix)
                .into_iter()
                .filter(|&proj_ix| claimed_projects.insert(proj_ix))
                .collect();
            if member_indices.is_empty() {
                continue;
            }
            if let Some(ws_option) = self.build_workspace_option(workspace_ix) {
                options.push(ws_option);
            }
            for proj_ix in member_indices {
                if let Some(proj_opt) = self.build_project_option(proj_ix, 1) {
                    options.push(proj_opt);
                }
            }
        }

        for proj_ix in 0..self.model.projects.len() {
            if !claimed_projects.contains(&proj_ix)
                && let Some(proj_opt) = self.build_project_option(proj_ix, 0)
            {
                options.push(proj_opt);
            }
        }

        options
    }

    fn workspace_for_project(&self, proj_ix: usize) -> Option<usize> {
        (0..self.model.workspaces.len()).find(|&ws_ix| {
            self.model
                .workspace_member_project_indices(ws_ix)
                .contains(&proj_ix)
        })
    }

    fn open_project_action_modal(
        &mut self,
        kind: ProjectActionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_palette_open = false;
        self.message_preview_modal_open = false;
        let supports_workspace = matches!(
            kind,
            ProjectActionKind::AddLanguage
                | ProjectActionKind::EnforceProtectedTerms
                | ProjectActionKind::SyncMissingKeys
                | ProjectActionKind::RemoveStaleKeys
                | ProjectActionKind::ManageDatabase
        );
        let options: Vec<ProjectOption> = if supports_workspace {
            self.build_add_language_tree_options()
        } else {
            (0..self.model.projects.len())
                .filter_map(|ix| self.build_project_option(ix, 0))
                .collect()
        };
        let active_ix = self.model.active_project_ix;
        let active_ws_ix = if supports_workspace {
            self.model
                .active_workspace_summary_ix
                .or_else(|| active_ix.and_then(|proj_ix| self.workspace_for_project(proj_ix)))
        } else {
            None
        };
        self.project_action_modal_open = true;
        self.project_action_modal.update(cx, |modal, cx| {
            modal.open(kind, options, active_ix, active_ws_ix, window, cx);
        });
        cx.notify();
    }

    /// Opens the project action modal directly for the project at `project_ix`.
    pub fn open_project_action_modal_for_project(
        &mut self,
        kind: ProjectActionKind,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(option) = self.build_project_option(project_ix, 0) else {
            return;
        };
        if option.is_locked || (kind != ProjectActionKind::AddTarget && !option.is_configured) {
            return;
        }
        self.command_palette_open = false;
        self.message_preview_modal_open = false;
        self.project_action_modal_open = true;
        self.project_action_modal.update(cx, |modal, cx| {
            modal.open_for_project(kind, option, window, cx);
        });
        cx.notify();
    }

    fn open_add_language_modal_for_workspace(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(option) = self.build_workspace_option(workspace_ix) else {
            return;
        };
        if !option.is_selectable() {
            return;
        }
        self.command_palette_open = false;
        self.message_preview_modal_open = false;
        self.project_action_modal_open = true;
        self.project_action_modal.update(cx, |modal, cx| {
            modal.open_for_project(ProjectActionKind::AddLanguage, option, window, cx);
        });
        cx.notify();
    }

    fn close_project_action_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.project_action_modal_open {
            return;
        }
        self.project_action_modal_open = false;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Opens the interactive message preview modal for `key` in `project_ix` or the active project.
    pub fn open_message_preview(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let proj = project_ix
            .and_then(|ix| self.model.projects.get(ix))
            .or_else(|| self.model.active_project());
        let Some(proj) = proj else {
            return;
        };
        let Ok(catalog) = polyglot_lib::load_catalog(&proj.root_dir, &proj.config) else {
            return;
        };
        let Some(snapshot) = polyglot_lib::build_message_preview(&catalog, key) else {
            return;
        };
        self.command_palette_open = false;
        self.project_action_modal_open = false;
        self.import_wizard_open = false;
        self.message_preview_modal_open = true;
        self.message_preview_modal.update(cx, |modal, cx| {
            modal.open(snapshot, window, cx);
        });
        cx.notify();
    }

    /// Opens a confirmation dialog before deleting `key` from all language files in the project.
    pub fn open_delete_message_dialog(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(target_proj_ix) else {
            return;
        };
        if self.is_project_ai_running(&proj.config_path) {
            return;
        }
        let project_name = proj.config.project.name.clone();
        let studio_entity = cx.entity().clone();
        let body = tf(
            keys::DIALOG_DELETE_MESSAGE_BODY,
            &[
                ("key", key.as_str().into()),
                ("project", project_name.as_str().into()),
            ],
        );

        window.open_dialog(cx, move |dialog, _window, cx| {
            let studio_delete = studio_entity.clone();
            let key_delete = key.clone();
            dialog
                .title(t(keys::DIALOG_DELETE_MESSAGE_TITLE))
                .w(px(440.))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(body.clone()),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(with_tooltip(
                            "delete-message-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-message-cancel-btn")
                                .accessibility_id("dialog.delete-message.cancel")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-message-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_DELETE_MESSAGE),
                            Button::new("delete-message-confirm-btn")
                                .accessibility_id("dialog.delete-message.confirm")
                                .accessibility_label(t(keys::DIALOG_DELETE_MESSAGE_BTN))
                                .small()
                                .danger()
                                .label(t(keys::DIALOG_DELETE_MESSAGE_BTN))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    studio_delete.update(cx, |s, cx| {
                                        s.delete_summary_message(
                                            Some(target_proj_ix),
                                            &key_delete,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )),
                )
        });
    }

    /// Deletes `key` (including multiline declarations and attached comments) across all language
    /// source files of the target project, refreshes the summary view, and schedules a re-compile
    /// so all compiled output formats stay in sync.
    pub fn delete_summary_message(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let (all_files, source_format, active_file_in_proj, root_dir, config, config_path) = {
            let Some(proj) = self.model.projects.get(target_proj_ix) else {
                return;
            };
            let files: Vec<PathBuf> = proj
                .files_by_locale
                .iter()
                .flat_map(|(_, list)| list.iter().cloned())
                .collect();
            (
                files,
                proj.config.project.source_format,
                proj.active_file.clone(),
                proj.root_dir.clone(),
                proj.config.clone(),
                proj.config_path.clone(),
            )
        };

        match polyglot_lib::delete_message_from_project_files(&all_files, key, source_format) {
            Ok(removed) if removed > 0 => {
                if let Some(open_path) = active_file_in_proj
                    && all_files.contains(&open_path)
                    && self.model.active_project_ix == Some(target_proj_ix)
                    && self.model.active_workspace_summary_ix.is_none()
                    && matches!(
                        self.model
                            .projects
                            .get(target_proj_ix)
                            .and_then(|p| p.active_doc.as_ref()),
                        Some(ActiveDocument::Source { .. })
                    )
                {
                    self.load_file_into_editor(&open_path, window, cx);
                }

                if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
                    let protected = TranslationStore::open_default()
                        .ok()
                        .and_then(|s| s.protected_term_matcher_for_project(&root_dir).ok())
                        .unwrap_or_default();
                    let fresh_status =
                        polyglot_lib::compute_project_status_with_protected(&catalog, &protected);
                    self.model
                        .status_cache
                        .insert(canonical_config_key(&config_path), fresh_status.clone());
                    if let Some(proj) = self.model.projects.get_mut(target_proj_ix) {
                        proj.status_summary = Some(fresh_status);
                    }
                }

                self.sync_project_summary_view(false, window, cx);
                self.schedule_compile(target_proj_ix, Duration::ZERO, window, cx);
                cx.notify();
            }
            Ok(_) => {}
            Err(err) => {
                warn!(error = %err, key = key, "failed to delete message from source files");
            }
        }
    }

    fn close_message_preview_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.message_preview_modal_open {
            return;
        }
        self.message_preview_modal_open = false;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn on_message_preview_modal_event(
        &mut self,
        _modal: &Entity<MessagePreviewModal>,
        event: &MessagePreviewModalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            MessagePreviewModalEvent::Closed => {
                self.close_message_preview_modal(window, cx);
            }
        }
    }

    /// Opens the project import wizard modal and closes other conflicting overlays.
    pub fn open_import_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command_palette_open = false;
        self.project_action_modal_open = false;
        self.message_preview_modal_open = false;
        self.import_wizard_open = true;
        self.import_wizard.update(cx, |wizard, cx| {
            wizard.open(window, cx);
        });
        cx.notify();
    }

    fn close_import_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.import_wizard_open {
            return;
        }
        self.import_wizard_open = false;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn on_import_wizard_event(
        &mut self,
        _modal: &Entity<ImportWizardModal>,
        event: &ImportWizardEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ImportWizardEvent::Closed => {
                self.close_import_wizard(window, cx);
            }
            ImportWizardEvent::PickSourceFolder => {
                self.prompt_import_source_folder(window, cx);
            }
            ImportWizardEvent::PickDestFolder => {
                self.prompt_import_dest_folder(window, cx);
            }
            ImportWizardEvent::ImportCompleted {
                config_path,
                file_count,
                project_name,
            } => {
                self.close_import_wizard(window, cx);
                let open_res = self.open_project_path(config_path, window, cx);
                if open_res.is_ok() {
                    window.push_notification(
                        Notification::success(tf(
                            keys::NOTIFICATION_IMPORT_COMPLETE_BODY,
                            &[
                                ("count", (*file_count).into()),
                                ("project", project_name.as_str().into()),
                            ],
                        ))
                        .title(t(keys::NOTIFICATION_IMPORT_COMPLETE_TITLE)),
                        cx,
                    );
                }
            }
        }
    }

    fn prompt_import_source_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        let wizard = self.import_wizard.clone();
        cx.spawn_in(window, async move |_this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = wizard.update_in(cx, |w, window, cx| {
                w.load_source_folder(&folder, window, cx);
            });
        })
        .detach();
    }

    fn prompt_import_dest_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        let wizard = self.import_wizard.clone();
        cx.spawn_in(window, async move |_this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = wizard.update_in(cx, |w, _window, cx| {
                w.set_dest_folder(folder, cx);
            });
        })
        .detach();
    }

    fn on_project_action_modal_event(
        &mut self,
        _modal: &Entity<ProjectActionModal>,
        event: &ProjectActionModalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProjectActionModalEvent::Closed => {
                self.close_project_action_modal(window, cx);
            }
            ProjectActionModalEvent::OpenProject => {
                self.close_project_action_modal(window, cx);
                self.on_open_project_click(window, cx);
            }
            ProjectActionModalEvent::NewProject => {
                self.close_project_action_modal(window, cx);
                self.on_new_project_click(window, cx);
            }
            ProjectActionModalEvent::SubmitNewSourceFile {
                project_ix,
                locale,
                raw_name,
            } => {
                self.submit_new_locale_file(*project_ix, locale, raw_name, window, cx);
                if let Some(err) = self.file_dialog_error.clone() {
                    self.project_action_modal.update(cx, |modal, cx| {
                        modal.set_file_error(Some(err), cx);
                    });
                } else {
                    self.close_project_action_modal(window, cx);
                }
            }
            ProjectActionModalEvent::SelectLanguage {
                project_ix,
                workspace_ix,
                tag,
            } => {
                self.close_project_action_modal(window, cx);
                if let Some(ws_ix) = workspace_ix {
                    self.add_target_locale_to_workspace(*ws_ix, tag.clone(), window, cx);
                } else {
                    self.add_target_locale(*project_ix, tag.clone(), window, cx);
                }
            }
            ProjectActionModalEvent::SelectOutputTarget { project_ix, format } => {
                self.close_project_action_modal(window, cx);
                self.add_output_target(*project_ix, *format, window, cx);
            }
            ProjectActionModalEvent::ConfirmEnforceProtectedTerms {
                project_ix,
                workspace_ix,
            } => {
                self.close_project_action_modal(window, cx);
                self.enforce_protected_terms_for_scope(*project_ix, *workspace_ix, window, cx);
            }
            ProjectActionModalEvent::ConfirmSyncMissingKeys {
                project_ix,
                workspace_ix,
            } => {
                self.close_project_action_modal(window, cx);
                self.sync_missing_keys_for_scope(*project_ix, *workspace_ix, window, cx);
            }
            ProjectActionModalEvent::ConfirmRemoveStaleKeys {
                project_ix,
                workspace_ix,
            } => {
                self.close_project_action_modal(window, cx);
                self.remove_stale_keys_for_scope(*project_ix, *workspace_ix, window, cx);
            }
            ProjectActionModalEvent::ConfirmManageDatabase {
                project_ix,
                workspace_ix,
            } => {
                self.close_project_action_modal(window, cx);
                self.delete_database_data_for_scope(*project_ix, *workspace_ix, window, cx);
            }
        }
    }

    fn delete_database_data_for_scope(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = if let Some(ws_ix) = workspace_ix {
            self.model
                .workspaces
                .get(ws_ix)
                .map(|ws| (ws.root_dir.clone(), ws.name.clone()))
        } else {
            self.model
                .projects
                .get(project_ix)
                .map(|p| (p.root_dir.clone(), p.config.project.name.clone()))
        };
        let Some((root, display_name)) = target else {
            return;
        };

        self.close_loaded_items_under_root(&root, window, cx);

        let result = self
            .open_translation_store()
            .and_then(|mut store| store.delete_workspace_data(&root));
        let note = match result {
            Ok(report) => {
                let any_deleted = report.projects_deleted > 0
                    || report.glossaries_deleted > 0
                    || report.tm_segments_deleted > 0
                    || report.search_documents_deleted > 0;
                if any_deleted {
                    Notification::success(tf(
                        keys::NOTIFICATION_MANAGE_DATABASE_SUCCESS,
                        &[("project", display_name.as_str().into())],
                    ))
                    .title(t(keys::NOTIFICATION_MANAGE_DATABASE_TITLE))
                } else {
                    Notification::info(tf(
                        keys::NOTIFICATION_MANAGE_DATABASE_NOOP,
                        &[("project", display_name.as_str().into())],
                    ))
                    .title(t(keys::NOTIFICATION_MANAGE_DATABASE_TITLE))
                }
            }
            Err(err) => Notification::error(tf(
                keys::NOTIFICATION_MANAGE_DATABASE_FAILED,
                &[("error", err.to_string().into())],
            ))
            .title(t(keys::NOTIFICATION_MANAGE_DATABASE_TITLE)),
        };
        window.push_notification(note, cx);
        cx.notify();
    }

    fn remove_stale_keys_for_scope(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.collect_scope_targets(project_ix, workspace_ix);
        if targets.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { remove_stale_keys_batch(targets) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_remove_stale_keys(outcome, window, cx);
            });
        })
        .detach();
    }

    fn finish_remove_stale_keys(
        &mut self,
        outcome: Result<RemoveStaleKeysBatchOutcome, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(batch) => {
                self.reload_active_editor_if_modified(&batch.written_files, window, cx);
                self.apply_refreshed_statuses(batch.updated_statuses, window, cx);
                for key in &batch.modified_project_keys {
                    if let Some(proj_ix) = self.project_index_by_key(key) {
                        self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
                    }
                }
                let note = if batch.deleted_keys > 0 {
                    Notification::success(tf(
                        keys::NOTIFICATION_REMOVE_STALE_SUCCESS,
                        &[
                            ("deleted", (batch.deleted_keys as i64).into()),
                            ("locales", (batch.affected_locales.len() as i64).into()),
                        ],
                    ))
                    .title(t(keys::NOTIFICATION_REMOVE_STALE_TITLE))
                } else {
                    Notification::info(t(keys::NOTIFICATION_REMOVE_STALE_NOOP))
                        .title(t(keys::NOTIFICATION_REMOVE_STALE_TITLE))
                };
                window.push_notification(note, cx);
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(tf(
                        keys::NOTIFICATION_REMOVE_STALE_FAILED,
                        &[("error", err.into())],
                    ))
                    .title(t(keys::NOTIFICATION_REMOVE_STALE_TITLE)),
                    cx,
                );
            }
        }
    }

    fn sync_missing_keys_for_scope(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.collect_scope_targets(project_ix, workspace_ix);
        if targets.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { sync_missing_keys_batch(targets) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_sync_missing_keys(outcome, window, cx);
            });
        })
        .detach();
    }

    fn finish_sync_missing_keys(
        &mut self,
        outcome: Result<SyncKeysBatchOutcome, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(batch) => {
                self.reload_active_editor_if_modified(&batch.written_files, window, cx);
                self.apply_refreshed_statuses(batch.updated_statuses, window, cx);
                if !batch.written_files.is_empty() {
                    self.refresh_tree(cx);
                }
                for key in &batch.modified_project_keys {
                    if let Some(proj_ix) = self.project_index_by_key(key) {
                        self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
                    }
                }
                let locales_count = batch.affected_locales.len() as i64;
                let note = if batch.added_keys > 0 && batch.deleted_keys > 0 {
                    Notification::success(tf(
                        keys::NOTIFICATION_SYNC_KEYS_ADDED_AND_DELETED,
                        &[
                            ("added", (batch.added_keys as i64).into()),
                            ("deleted", (batch.deleted_keys as i64).into()),
                            ("locales", locales_count.into()),
                        ],
                    ))
                    .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE))
                } else if batch.added_keys > 0 {
                    Notification::success(tf(
                        keys::NOTIFICATION_SYNC_KEYS_ADDED,
                        &[
                            ("added", (batch.added_keys as i64).into()),
                            ("locales", locales_count.into()),
                        ],
                    ))
                    .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE))
                } else if batch.deleted_keys > 0 {
                    Notification::success(tf(
                        keys::NOTIFICATION_SYNC_KEYS_DELETED,
                        &[
                            ("deleted", (batch.deleted_keys as i64).into()),
                            ("locales", locales_count.into()),
                        ],
                    ))
                    .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE))
                } else {
                    Notification::info(t(keys::NOTIFICATION_SYNC_KEYS_NOOP))
                        .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE))
                };
                window.push_notification(note, cx);
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(tf(
                        keys::NOTIFICATION_SYNC_KEYS_FAILED,
                        &[("error", err.into())],
                    ))
                    .title(t(keys::NOTIFICATION_SYNC_KEYS_TITLE)),
                    cx,
                );
            }
        }
    }

    fn collect_scope_targets(
        &self,
        project_ix: usize,
        workspace_ix: Option<usize>,
    ) -> Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)> {
        let project_indices: Vec<usize> = if let Some(ws_ix) = workspace_ix {
            self.model.workspace_member_project_indices(ws_ix)
        } else {
            vec![project_ix]
        };

        project_indices
            .into_iter()
            .filter_map(|ix| {
                let proj = self.model.projects.get(ix)?;
                if !proj.is_configured
                    || proj.is_missing
                    || self.is_project_ai_running(&proj.config_path)
                {
                    return None;
                }
                Some((
                    canonical_config_key(&proj.config_path),
                    proj.root_dir.clone(),
                    proj.config.clone(),
                ))
            })
            .collect()
    }

    fn enforce_protected_terms_for_scope(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_indices: Vec<usize> = if let Some(ws_ix) = workspace_ix {
            self.model.workspace_member_project_indices(ws_ix)
        } else {
            vec![project_ix]
        };

        let targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)> = project_indices
            .into_iter()
            .filter_map(|ix| {
                let proj = self.model.projects.get(ix)?;
                if !proj.is_configured
                    || proj.is_missing
                    || self.is_project_ai_running(&proj.config_path)
                {
                    return None;
                }
                Some((
                    canonical_config_key(&proj.config_path),
                    proj.root_dir.clone(),
                    proj.config.clone(),
                ))
            })
            .collect();

        if targets.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { enforce_protected_terms_batch(targets) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_enforce_protected_terms(outcome, window, cx);
            });
        })
        .detach();
    }

    fn finish_enforce_protected_terms(
        &mut self,
        outcome: Result<EnforceProtectedBatchOutcome, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(batch) => {
                self.reload_active_editor_if_modified(&batch.written_files, window, cx);
                self.apply_refreshed_statuses(batch.updated_statuses, window, cx);
                for key in &batch.modified_project_keys {
                    if let Some(proj_ix) = self.project_index_by_key(key) {
                        self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
                    }
                }
                if batch.reverted_translations > 0 {
                    window.push_notification(
                        Notification::success(tf(
                            keys::NOTIFICATION_ENFORCE_PROTECTED_SUCCESS,
                            &[
                                ("translations", (batch.reverted_translations as i64).into()),
                                ("messages", (batch.affected_messages as i64).into()),
                                ("locales", (batch.affected_locales.len() as i64).into()),
                            ],
                        ))
                        .title(t(keys::NOTIFICATION_ENFORCE_PROTECTED_TITLE)),
                        cx,
                    );
                } else {
                    window.push_notification(
                        Notification::info(t(keys::NOTIFICATION_ENFORCE_PROTECTED_NOOP))
                            .title(t(keys::NOTIFICATION_ENFORCE_PROTECTED_TITLE)),
                        cx,
                    );
                }
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(tf(
                        keys::NOTIFICATION_ENFORCE_PROTECTED_FAILED,
                        &[("error", err.into())],
                    ))
                    .title(t(keys::NOTIFICATION_ENFORCE_PROTECTED_TITLE)),
                    cx,
                );
            }
        }
    }

    fn reload_active_editor_if_modified(
        &mut self,
        written_files: &HashSet<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if written_files.is_empty() || self.model.active_workspace_summary_ix.is_some() {
            return;
        }
        let open_path =
            self.model
                .active_project()
                .and_then(|proj| match proj.active_doc.as_ref() {
                    Some(ActiveDocument::Source { path, .. }) => Some(path.clone()),
                    _ => None,
                });
        let Some(path) = open_path else {
            return;
        };
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        let matches_written = written_files
            .iter()
            .any(|wf| wf == &path || wf.canonicalize().ok().as_ref() == Some(&canonical));
        if matches_written {
            self.load_file_into_editor(&path, window, cx);
        }
    }

    fn build_all_targets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_source_save();
        let indices: Vec<usize> = (0..self.model.projects.len()).collect();
        self.build_projects_with_notification(indices, window, cx);
    }

    fn format_all_project_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets: Vec<(PathBuf, polyglot_lib::PolyglotConfig)> = self
            .model
            .projects
            .iter()
            .filter(|proj| {
                proj.is_configured
                    && !proj.is_missing
                    && !self.is_project_ai_running(&proj.config_path)
            })
            .map(|proj| (proj.root_dir.clone(), proj.config.clone()))
            .collect();
        if targets.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { format_projects_batch(targets) })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_format_all_project_files(outcome, window, cx);
            });
        })
        .detach();
    }

    fn finish_format_all_project_files(
        &mut self,
        outcome: Result<FormatFilesBatchOutcome, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(batch) => {
                self.reload_active_editor_if_modified(&batch.formatted_files, window, cx);
                let formatted = batch.formatted_files.len() as i64;
                let skipped = batch.skipped_count as i64;
                let note = if formatted > 0 && skipped > 0 {
                    Notification::warning(tf(
                        keys::NOTIFICATION_FORMAT_FILES_SUCCESS_SKIPPED,
                        &[("formatted", formatted.into()), ("skipped", skipped.into())],
                    ))
                    .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE))
                } else if formatted > 0 {
                    Notification::success(tf(
                        keys::NOTIFICATION_FORMAT_FILES_SUCCESS,
                        &[("count", formatted.into())],
                    ))
                    .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE))
                } else if skipped > 0 {
                    Notification::warning(tf(
                        keys::NOTIFICATION_FORMAT_FILES_NOOP_SKIPPED,
                        &[("skipped", skipped.into())],
                    ))
                    .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE))
                } else {
                    Notification::info(t(keys::NOTIFICATION_FORMAT_FILES_NOOP))
                        .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE))
                };
                window.push_notification(note, cx);
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(tf(
                        keys::NOTIFICATION_FORMAT_FILES_FAILED,
                        &[("error", err.into())],
                    ))
                    .title(t(keys::NOTIFICATION_FORMAT_FILES_TITLE)),
                    cx,
                );
            }
        }
    }

    fn build_projects_with_notification(
        &mut self,
        project_indices: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets: Vec<(PathBuf, PathBuf)> = project_indices
            .into_iter()
            .filter_map(|ix| {
                let proj = self.model.projects.get(ix)?;
                if !proj.is_configured || self.is_project_ai_running(&proj.config_path) {
                    return None;
                }
                let config_path = proj.config_path.clone();
                let key = canonical_config_key(&config_path);
                Some((key, config_path))
            })
            .collect();

        if targets.is_empty() {
            window.push_notification(
                Notification::info(t(keys::NOTIFICATION_BUILD_NO_PROJECTS))
                    .title(t(keys::NOTIFICATION_BUILD_TITLE)),
                cx,
            );
            return;
        }

        for (key, _) in &targets {
            if let Some(ix) = self.project_index_by_key(key)
                && let Some(proj) = self.model.projects.get_mut(ix)
            {
                proj.status = CompileStatus::Compiling;
            }
        }
        cx.notify();

        let rt = self.tokio_rt.clone();
        let started_at = Instant::now();
        let task = cx.spawn_in(window, async move |this, cx| {
            let results = cx
                .background_spawn(async move { compile_projects_batch(&rt, targets) })
                .await;
            let elapsed = started_at.elapsed();

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_build_with_notification(results, elapsed, window, cx);
            });
        });

        self.build_all_task = Some(task);
    }

    fn finish_build_with_notification(
        &mut self,
        results: Vec<(
            PathBuf,
            anyhow::Result<(polyglot_lib::PolyglotConfig, polyglot_lib::BuildReport)>,
        )>,
        elapsed: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_count = results.len();
        let mut total_errors = 0usize;
        let mut total_warnings = 0usize;

        for (key, res) in results {
            match &res {
                Ok((_, report)) => {
                    total_errors += report.error_count();
                    total_warnings += report.warning_count();
                }
                Err(_) => {
                    total_errors += 1;
                }
            }
            self.apply_compile_task_result(&key, res, window, cx);
        }

        let summary =
            format_build_notification_summary(project_count, total_errors, total_warnings, elapsed);
        let note = if total_errors > 0 {
            Notification::error(summary).title(t(keys::NOTIFICATION_BUILD_FAILED_TITLE))
        } else if total_warnings > 0 {
            Notification::warning(summary).title(t(keys::NOTIFICATION_BUILD_WARNINGS_TITLE))
        } else {
            Notification::success(summary).title(t(keys::NOTIFICATION_BUILD_SUCCESS_TITLE))
        };
        window.push_notification(note, cx);
    }

    fn show_active_project_summary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project_ix) = self.model.active_project_ix else {
            return;
        };
        self.model.clear_workspace_summary();
        let is_configured = self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured);
        if is_configured {
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.set_active_project_summary();
            }
            self.sync_project_summary_view(false, window, cx);
            self.sync_tree_selection_to_active_doc(cx);
            self.persist_session(cx);
            cx.notify();
        }
    }

    fn on_command_palette_event(
        &mut self,
        _palette: &Entity<CommandPaletteView>,
        event: &CommandPaletteEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            CommandPaletteEvent::Closed => {
                self.close_command_palette(window, cx);
            }
            CommandPaletteEvent::Selected { command_id } => {
                self.close_command_palette(window, cx);
                self.execute_command_palette_item(command_id, window, cx);
            }
        }
    }

    fn open_new_glossary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ws_ix) = self.model.active_workspace_summary_ix {
            if let Some(proj_ix) = self.first_project_ix_in_workspace(ws_ix) {
                self.open_glossary_wizard_with_scope(proj_ix, GlossaryScope::Workspace, window, cx);
            }
        } else if let Some(proj_ix) = self.model.active_project_ix {
            self.open_glossary_wizard(proj_ix, window, cx);
        }
    }

    fn execute_command_palette_item(
        &mut self,
        command_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command_id {
            "add-language" => {
                self.open_project_action_modal(ProjectActionKind::AddLanguage, window, cx);
            }
            "add-translation" => {
                self.submit_ai_quick_prompt(t(keys::AI_CHAT_QUICK_PROMPT_5), window, cx);
            }
            "new-glossary" => {
                self.open_new_glossary(window, cx);
            }
            "import-glossary" => {
                self.prompt_import_glossary(cx);
            }
            "enforce-protected-terms" => {
                self.open_project_action_modal(
                    ProjectActionKind::EnforceProtectedTerms,
                    window,
                    cx,
                );
            }
            "sync-missing-keys" => {
                self.open_project_action_modal(ProjectActionKind::SyncMissingKeys, window, cx);
            }
            "remove-stale-keys" => {
                self.open_project_action_modal(ProjectActionKind::RemoveStaleKeys, window, cx);
            }
            "new-project" => {
                self.on_new_project_click(window, cx);
            }
            "open-project" => {
                self.on_open_project_click(window, cx);
            }
            "import-localizations" => {
                self.open_import_wizard(window, cx);
            }
            "open-sandbox" => {
                self.open_or_download_sandbox(false, window, cx);
            }
            "reset-sandbox" => {
                self.open_or_download_sandbox(true, window, cx);
            }
            "manage-database" => {
                self.open_project_action_modal(ProjectActionKind::ManageDatabase, window, cx);
            }
            "show-project" => {
                self.show_active_project_summary(window, cx);
            }
            "build-project" => {
                self.build_all_targets(window, cx);
            }
            "format-files" => {
                self.format_all_project_files(window, cx);
            }
            "new-source-file" => {
                self.open_project_action_modal(ProjectActionKind::NewSourceFile, window, cx);
            }
            "add-target" => {
                self.open_project_action_modal(ProjectActionKind::AddTarget, window, cx);
            }
            "toggle-sidebar" => {
                self.set_sidebar_visible(!self.show_sidebar, cx);
            }
            "toggle-editor" => {
                self.set_editor_visible(!self.show_editor, cx);
            }
            "toggle-diagnostics" => {
                self.set_diagnostics_visible(!self.show_diagnostics, cx);
            }
            "toggle-history" => {
                self.set_history_visible(!self.show_history, cx);
            }
            "toggle-ai-assistant" => {
                self.set_ai_chat_visible(!self.show_ai_chat, cx);
            }
            "next-project" => {
                self.select_adjacent_project_tab(1, window, cx);
            }
            "prev-project" => {
                self.select_adjacent_project_tab(-1, window, cx);
            }
            "new-window" => {
                crate::open_new_studio_window(cx);
            }
            "switch-window" => {
                crate::switch_to_next_window(cx);
            }
            _ => {}
        }
    }

    fn select_adjacent_project_tab(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.model.projects.len();
        if len > 1
            && let Some(cur) = self.model.active_project_ix
        {
            let next = (cur as isize + delta).rem_euclid(len as isize) as usize;
            self.switch_project_tab(next, window, cx);
        }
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
        let workspace_config_editor = cx.new(|cx| WorkspaceConfigEditorView::new(window, cx));
        let project_summary = cx.new(|cx| ProjectSummaryView::new(window, cx));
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
        let ws_config_sub = cx.subscribe_in(
            &workspace_config_editor,
            window,
            Self::on_workspace_config_editor_event,
        );
        let summary_sub = cx.subscribe_in(&project_summary, window, Self::on_project_summary_event);
        let tree_event_sub = cx.subscribe_in(&tree_state, window, Self::on_tree_event);
        let tree_observe_sub = cx.observe_in(&tree_state, window, Self::on_tree_state_changed);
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
        let window_id = window.window_handle().window_id().as_u64();
        let initial_title = t(keys::MENU_APP_NAME);
        crate::register_window(window.window_handle(), initial_title.clone(), cx);
        window.set_window_title(&initial_title);

        let activation_sub = cx.observe_window_activation(window, |studio, window, cx| {
            if window.is_window_active() {
                crate::set_active_window_in_registry(studio.window_id, cx);
                studio.sync_app_menus(cx);
            }
        });
        let weak_close = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let mut menu_state: Option<(MenuPanelVisibility, Vec<PathBuf>)> = None;
            let _ = weak_close.update(cx, |studio, cx| {
                studio.settings.layout.window_bounds = Some(SavedWindowBounds::from_window_bounds(
                    window.window_bounds(),
                ));
                studio.persist_session(cx);
                menu_state = Some((
                    studio.menu_panel_visibility(),
                    studio.settings.recent_projects.clone(),
                ));
            });
            crate::unregister_window(window_id, cx);
            if let Some((panels, recents)) = menu_state {
                set_app_menus_with_panels(panels, &recents, cx);
            }
            true
        });
        let quit_sub = cx.on_app_quit(|studio, cx| {
            studio.persist_session(cx);
            async {}
        });

        let show_sidebar = settings.layout.show_sidebar;
        let show_editor = settings.layout.show_editor;
        let show_diagnostics = settings.layout.show_diagnostics;
        let show_history = settings.layout.show_history;
        let show_ai_chat = settings.layout.show_ai_chat;
        let left_sidebar_width = settings
            .layout
            .left_sidebar_width
            .unwrap_or(DEFAULT_LEFT_SIDEBAR_WIDTH)
            .clamp(170.0, 420.0);
        let history_panel_width = settings
            .layout
            .history_panel_width
            .unwrap_or(DEFAULT_HISTORY_PANEL_WIDTH)
            .clamp(260.0, 520.0);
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
        let mut ai_session = WindowAiSession::new();
        ai_session.draft_input = settings.session.no_project_ai_draft.clone();

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let command_palette = cx.new(|cx| CommandPaletteView::new(window, cx));
        let command_palette_sub =
            cx.subscribe_in(&command_palette, window, Self::on_command_palette_event);
        let project_action_modal = cx.new(|cx| ProjectActionModal::new(window, cx));
        let project_action_modal_sub = cx.subscribe_in(
            &project_action_modal,
            window,
            Self::on_project_action_modal_event,
        );
        let message_preview_modal = cx.new(|cx| MessagePreviewModal::new(window, cx));
        let message_preview_modal_sub = cx.subscribe_in(
            &message_preview_modal,
            window,
            Self::on_message_preview_modal_event,
        );
        let import_wizard = cx.new(|cx| ImportWizardModal::new(window, cx));
        let import_wizard_sub =
            cx.subscribe_in(&import_wizard, window, Self::on_import_wizard_event);
        let glossary_view = cx.new(|cx| GlossaryView::new(window, cx));
        let glossary_view_sub =
            cx.subscribe_in(&glossary_view, window, Self::on_glossary_view_event);
        let glossary_wizard = cx.new(|cx| GlossaryWizardModal::new(window, cx));
        let glossary_wizard_sub =
            cx.subscribe_in(&glossary_wizard, window, Self::on_glossary_wizard_event);
        let history_panel = cx.new(|cx| HistoryPanelView::new(window, cx));
        let history_panel_sub =
            cx.subscribe_in(&history_panel, window, Self::on_history_panel_event);
        let toolbar_search_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(t(keys::TOOLBAR_SEARCH_PLACEHOLDER)));
        let toolbar_search_sub = cx.subscribe_in(
            &toolbar_search_input,
            window,
            Self::on_toolbar_search_input_event,
        );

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
            node_meta: HashMap::new(),
            source_editor,
            output_editor,
            config_editor,
            workspace_config_editor,
            editing_workspace_config: false,
            project_summary,
            command_palette,
            command_palette_open: false,
            project_action_modal,
            project_action_modal_open: false,
            message_preview_modal,
            message_preview_modal_open: false,
            import_wizard,
            import_wizard_open: false,
            glossary_view,
            glossary_wizard,
            glossary_wizard_open: false,
            history_panel,
            show_history,
            history_panel_width,
            history_selected_locales: HashMap::new(),
            toolbar_search_input,
            toolbar_search_focused: false,
            toolbar_search_open: false,
            toolbar_search_query: String::new(),
            toolbar_search_rows: Vec::new(),
            toolbar_search_selected_ix: None,
            toolbar_search_list_state: ListState::new(0, ListAlignment::Top, px(300.)),
            toolbar_search_task: None,
            diagnostics_list_state: ListState::new(0, ListAlignment::Top, px(300.)),
            expanded_diagnostic_groups: HashSet::new(),
            last_synced_source_text: None,
            force_gui_config_paths: HashSet::new(),
            show_sidebar,
            show_editor,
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
            ai_chat_list_state: ListState::new(0, ListAlignment::Top, px(400.)),
            ai_keystore,
            ai_client,
            ai_providers,
            ai_models_loading: false,
            ai_has_models: false,
            model_select,
            selected_model,
            ai_session,
            settings_active_tab: 0,
            settings_expanded_provider: None,
            settings_key_inputs: HashMap::new(),
            settings_provider_search: None,
            settings_provider_search_sub: None,
            settings_max_tool_rounds_input: None,
            settings_max_tool_rounds_sub: None,
            settings_key_error: None,
            file_dialog_error: None,
            file_dialog_sub: None,
            tokio_rt,
            compile_tasks: HashMap::new(),
            build_all_task: None,
            model_load_task: None,
            watch_task: None,
            _watcher: None,
            db_path: None,
            db_known_present: false,
            database_missing: false,
            db_reinit_error: None,
            db_watch_task: None,
            _db_watcher: None,
            db_sync_queue: VecDeque::new(),
            db_sync_progress: DbSyncProgress::default(),
            db_sync_task: None,
            history_refresh_task: None,
            history_load_more_task: None,
            history_revert_task: None,
            history_request_gen: 0,
            history_edited_only: true,
            history_cursor: None,
            history_page_cache: Vec::new(),
            sandbox_progress: SandboxProgress::Idle,
            sandbox_download_bytes: None,
            sandbox_task: None,
            _sandbox_size_task: None,
            last_self_save: None,
            pending_source_save: None,
            source_save_task: None,
            window_id,
            persist_empty_session: true,
            _subscriptions: vec![
                sub,
                config_sub,
                ws_config_sub,
                summary_sub,
                tree_event_sub,
                tree_observe_sub,
                chat_sub,
                model_sub,
                appearance_sub,
                bounds_sub,
                activation_sub,
                quit_sub,
                command_palette_sub,
                project_action_modal_sub,
                message_preview_modal_sub,
                import_wizard_sub,
                glossary_view_sub,
                glossary_wizard_sub,
                history_panel_sub,
                toolbar_search_sub,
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
                    usage: None,
                    duration: None,
                },
                AiChatEntryFixture::Notice { is_error, content } => {
                    ChatEntry::Notice { is_error, content }
                }
            })
            .collect();

        self.ai_session.entries = entries;
        cx.notify();
    }

    fn restore_saved_workspace(&mut self, saved_ws_root: &Path) {
        if !saved_ws_root.join("polyglot.toml").exists() {
            return;
        }
        if let Err(err) = self.model.open_path(saved_ws_root) {
            warn!(
                error = %err,
                path = %saved_ws_root.display(),
                "skipping saved session workspace that failed to load"
            );
        }
    }

    fn restore_saved_project(
        &mut self,
        saved_proj: crate::settings::SavedProjectSession,
        projects_to_compile: &mut Vec<usize>,
    ) {
        if !saved_proj.root_dir.join("polyglot.toml").exists() {
            return;
        }
        let proj_ix = match self.model.open_project(&saved_proj.root_dir) {
            Ok(ix) => ix,
            Err(err) => {
                warn!(
                    error = %err,
                    path = %saved_proj.root_dir.display(),
                    "skipping saved session project that failed to load"
                );
                return;
            }
        };
        let Some(proj) = self.model.projects.get_mut(proj_ix) else {
            return;
        };
        let key = canonical_config_key(&proj.config_path);
        if self.ai_session.draft_input.is_empty() && !saved_proj.ai_draft_prompt.is_empty() {
            self.ai_session.draft_input = saved_proj.ai_draft_prompt;
        }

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

    fn open_startup_path(&mut self, path: &Path, projects_to_compile: &mut Vec<usize>) {
        match self.model.open_path(path) {
            Ok(OpenPathResult::Project(proj_ix)) => {
                if let Some(root_dir) = self.model.projects.get(proj_ix).map(|p| p.root_dir.clone())
                {
                    self.settings.record_recent_project(&root_dir);
                }
            }
            Ok(OpenPathResult::Workspace {
                workspace_ix,
                project_indices,
            }) => {
                if let Some(ws_root) = self
                    .model
                    .workspaces
                    .get(workspace_ix)
                    .map(|ws| ws.root_dir.clone())
                {
                    self.settings.record_recent_project(&ws_root);
                }
                for proj_ix in project_indices {
                    let is_configured = self
                        .model
                        .projects
                        .get(proj_ix)
                        .is_some_and(|p| p.is_configured);
                    if is_configured && !projects_to_compile.contains(&proj_ix) {
                        projects_to_compile.push(proj_ix);
                    }
                }
            }
            Err(err) => {
                warn!(error = %err, path = %path.display(), "failed to open startup path");
            }
        }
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

        for saved_ws_root in &saved_session.open_workspaces {
            self.restore_saved_workspace(saved_ws_root);
        }

        for saved_proj in saved_session.open_projects {
            let proj_canon = canonical_config_key(&saved_proj.root_dir);
            let inside_broken_ws = self.model.workspaces.iter().any(|w| {
                w.config_error.is_some()
                    && proj_canon.starts_with(canonical_config_key(&w.root_dir))
            });
            if inside_broken_ws {
                continue;
            }
            self.restore_saved_project(saved_proj, &mut projects_to_compile);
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
        for path in &initial_paths {
            self.open_startup_path(path, &mut projects_to_compile);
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
        } else if let Some(ws_ix) = self
            .model
            .workspaces
            .iter()
            .position(|w| w.config_error.is_some())
        {
            self.refresh_tree(cx);
            self.open_workspace_config_editor(ws_ix, Some(ConfigEditorMode::Toml), window, cx);
        } else {
            self.refresh_tree(cx);
        }

        self.restore_active_chat_draft(window, cx);
        self.schedule_db_sync(&projects_to_compile, window, cx);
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
        if !self.persist_empty_session
            && self.model.projects.is_empty()
            && self.model.workspaces.is_empty()
        {
            return;
        }
        self.save_active_chat_draft(cx);

        self.settings.layout.show_sidebar = self.show_sidebar;
        self.settings.layout.show_editor = self.show_editor;
        self.settings.layout.show_diagnostics = self.show_diagnostics;
        self.settings.layout.show_history = self.show_history;
        self.settings.layout.show_ai_chat = self.show_ai_chat;
        self.settings.layout.left_sidebar_width = Some(self.left_sidebar_width);
        self.settings.layout.history_panel_width = Some(self.history_panel_width);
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
                Some(ActiveDocument::Glossary { .. }) => None,
                None => None,
            };
            open_projects.push(SavedProjectSession {
                root_dir: proj.root_dir.clone(),
                active_doc,
                ai_draft_prompt: String::new(),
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
        self.settings.session.no_project_ai_draft = self.ai_session.draft_input.clone();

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

    fn has_active_ai_scope(&self) -> bool {
        self.model.active_workspace_summary_ix.is_some() || self.model.active_project_ix.is_some()
    }

    fn active_ai_session(&self) -> &WindowAiSession {
        &self.ai_session
    }

    fn is_project_ai_running(&self, config_path: &Path) -> bool {
        let key = canonical_config_key(config_path);
        (self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key))
            || crate::is_project_locked_globally(&key)
    }

    fn is_active_project_ai_locked(&self) -> bool {
        if !self.ai_session.streaming {
            return false;
        }
        if let Some(ws_ix) = self.model.active_workspace_summary_ix {
            return self
                .model
                .workspace_member_project_indices(ws_ix)
                .into_iter()
                .filter_map(|ix| self.model.projects.get(ix))
                .any(|p| self.is_project_ai_running(&p.config_path));
        }
        self.active_project_key()
            .is_some_and(|key| self.is_project_ai_running(&key))
    }

    fn is_project_watch_muted(&self, config_path: &Path) -> bool {
        if !self.ai_session.is_watch_muted() {
            return false;
        }
        let key = canonical_config_key(config_path);
        self.ai_session.active_target_keys.contains(&key)
    }

    fn save_active_chat_draft(&mut self, cx: &mut Context<Self>) {
        self.ai_session.draft_input = self.chat_input.read(cx).value().to_string();
    }

    fn restore_active_chat_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.ai_session.draft_input.clone();
        self.chat_input.update(cx, |input, cx| {
            input.set_value(draft, window, cx);
        });
    }

    /// Opens a project or workspace at `path` in this window, focusing an existing window if already open elsewhere.
    pub fn open_project_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let candidate_keys = manifest_config_keys(path);
        if let Some((owner_window_id, _)) =
            crate::find_window_owning_any_path(self.window_id, &candidate_keys, cx)
        {
            crate::focus_window_by_id(owner_window_id, cx);
            window.push_notification(
                Notification::info(t(keys::NOTIFICATION_ALREADY_OPEN_OTHER_WINDOW)),
                cx,
            );
            return Ok(());
        }

        let opened = self.model.open_path(path)?;
        self.restore_panels_if_all_hidden();
        let mut focus_broken_ws: Option<usize> = None;
        let (focus_ix, compile_indices) = match opened {
            OpenPathResult::Project(proj_ix) => {
                if let Some(proj) = self.model.projects.get(proj_ix) {
                    let root_dir = proj.root_dir.clone();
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
                    if ws.config_error.is_some() && project_indices.is_empty() {
                        focus_broken_ws = Some(workspace_ix);
                    }
                }
                (project_indices.first().copied(), project_indices)
            }
        };

        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to persist recent projects");
        }
        self.sync_window_owned_paths(cx);
        self.sync_app_menus(cx);

        if let Some(ws_ix) = focus_broken_ws {
            self.refresh_tree(cx);
            self.open_workspace_config_editor(ws_ix, Some(ConfigEditorMode::Toml), window, cx);
        } else if let Some(proj_ix) = focus_ix {
            self.activate_project_ui(proj_ix, window, cx);
        } else {
            self.refresh_tree(cx);
        }
        self.persist_session(cx);
        self.schedule_db_sync(&compile_indices, window, cx);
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

    fn window_title(&self) -> String {
        let app_name = t(keys::MENU_APP_NAME);
        if let Some(ws_ix) = self.model.active_workspace_summary_ix
            && let Some(ws) = self.model.workspaces.get(ws_ix)
        {
            return format!("{} — {app_name}", ws.name);
        }
        if let Some(proj) = self.model.active_project() {
            return format!("{} — {app_name}", proj.config.project.name);
        }
        app_name
    }

    fn sync_window_owned_paths(&self, cx: &mut Context<Self>) {
        let mut owned = HashSet::new();
        for ws in &self.model.workspaces {
            owned.insert(canonical_config_key(&ws.config_path));
        }
        for proj in &self.model.projects {
            owned.insert(canonical_config_key(&proj.config_path));
        }
        crate::set_window_owned_paths(self.window_id, owned, cx);
    }

    fn sync_window_title_and_menus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.window_title();
        window.set_window_title(&title);
        self.sync_window_owned_paths(cx);
        crate::set_window_title_in_registry(self.window_id, title, cx);
        self.sync_app_menus(cx);
    }

    fn menu_panel_visibility(&self) -> MenuPanelVisibility {
        MenuPanelVisibility {
            show_sidebar: self.show_sidebar,
            show_editor: self.show_editor,
            show_diagnostics: self.show_diagnostics,
            show_history: self.show_history,
            show_ai_chat: self.show_ai_chat,
        }
    }

    fn sync_app_menus(&self, cx: &mut Context<Self>) {
        crate::set_window_title_in_registry(self.window_id, self.window_title(), cx);
        set_app_menus_with_panels(
            self.menu_panel_visibility(),
            &self.settings.recent_projects,
            cx,
        );
    }

    fn switch_project_tab(&mut self, proj_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_source_save();
        if self.model.active_project_ix == Some(proj_ix) {
            return;
        }
        if self.model.select_project(proj_ix).is_some() {
            self.activate_project_ui_with_tree(proj_ix, false, window, cx);
            self.persist_session(cx);
            if self.model.active_project().is_some_and(|p| {
                p.is_configured && p.report.is_none() && !self.is_project_ai_running(&p.config_path)
            }) {
                self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
            }
        }
    }

    fn close_current_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.layout.window_bounds = Some(SavedWindowBounds::from_window_bounds(
            window.window_bounds(),
        ));
        self.persist_session(cx);
        crate::unregister_window(self.window_id, cx);
        set_app_menus_with_panels(
            self.menu_panel_visibility(),
            &self.settings.recent_projects,
            cx,
        );
        window.remove_window();
    }

    fn close_project_tab(&mut self, proj_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_source_save();
        if let Some(proj) = self.model.projects.get(proj_ix) {
            let key = canonical_config_key(&proj.config_path);
            if self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key) {
                self.finish_ai_session(true, window, cx);
            }
            self.compile_tasks.remove(&key);
            self.db_sync_queue.retain(|job| job.project_key != key);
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
        self.persist_session(cx);
        if self.model.projects.is_empty() && self.model.workspaces.is_empty() {
            self.hide_all_panels_for_launch();
        }
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    /// Closes every open project tab except `keep_ix`, keeping that project active.
    pub fn close_other_project_tabs(
        &mut self,
        keep_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.model.projects.len();
        if keep_ix >= len || len <= 1 {
            return;
        }
        self.flush_pending_source_save();
        let closing_keys: Vec<PathBuf> = self
            .model
            .projects
            .iter()
            .enumerate()
            .filter(|(ix, _)| *ix != keep_ix)
            .map(|(_, proj)| canonical_config_key(&proj.config_path))
            .collect();
        let mut stop_ai = false;
        for key in closing_keys {
            if self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key) {
                stop_ai = true;
            }
            self.compile_tasks.remove(&key);
            self.db_sync_queue.retain(|job| job.project_key != key);
            self.force_gui_config_paths.remove(&key);
            self.pending_output_restore.remove(&key);
            self.clear_project_tree_expanded_state(&key);
        }
        if stop_ai {
            self.finish_ai_session(true, window, cx);
        }
        for ix in (0..len).rev() {
            if ix != keep_ix {
                self.model.close_project(ix);
            }
        }
        if !self.model.projects.is_empty() {
            self.activate_project_ui(0, window, cx);
        }
        self.persist_session(cx);
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    /// Closes all open project tabs in this window.
    pub fn close_all_project_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.model.projects.len();
        if len == 0 {
            return;
        }
        self.flush_pending_source_save();
        let closing_keys: Vec<PathBuf> = self
            .model
            .projects
            .iter()
            .map(|proj| canonical_config_key(&proj.config_path))
            .collect();
        let mut stop_ai = false;
        for key in closing_keys {
            if self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key) {
                stop_ai = true;
            }
            self.compile_tasks.remove(&key);
            self.db_sync_queue.retain(|job| job.project_key != key);
            self.force_gui_config_paths.remove(&key);
            self.pending_output_restore.remove(&key);
            self.clear_project_tree_expanded_state(&key);
        }
        if stop_ai {
            self.finish_ai_session(true, window, cx);
        }
        for ix in (0..len).rev() {
            self.model.close_project(ix);
        }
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
        self.persist_session(cx);
        if self.model.projects.is_empty() && self.model.workspaces.is_empty() {
            self.hide_all_panels_for_launch();
        }
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    fn close_workspace(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_source_save();
        if let Some(ws) = self.model.workspaces.get(workspace_ix) {
            let ws_key = format!("ws:{}", canonical_config_key(&ws.root_dir).display());
            self.tree_expanded_state.remove(&ws_key);
        }
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);
        let mut stop_ai = false;
        for proj_ix in member_indices {
            if let Some(proj) = self.model.projects.get(proj_ix) {
                let key = canonical_config_key(&proj.config_path);
                if self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key) {
                    stop_ai = true;
                }
                self.compile_tasks.remove(&key);
                self.db_sync_queue.retain(|job| job.project_key != key);
                self.force_gui_config_paths.remove(&key);
                self.pending_output_restore.remove(&key);
                self.clear_project_tree_expanded_state(&key);
            }
        }
        if stop_ai {
            self.finish_ai_session(true, window, cx);
        }
        self.editing_workspace_config = false;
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
        self.persist_session(cx);
        if self.model.projects.is_empty() && self.model.workspaces.is_empty() {
            self.hide_all_panels_for_launch();
        }
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    /// Closes all open workspaces and projects and resets project-scoped UI views and tasks.
    fn close_all_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_source_save();
        if self.ai_session.streaming {
            self.finish_ai_session(true, window, cx);
        }
        self.compile_tasks.clear();
        self.build_all_task = None;
        self.toolbar_search_task = None;
        self.clear_db_sync_state();
        self.force_gui_config_paths.clear();
        self.pending_output_restore.clear();
        self.tree_expanded_state.clear();
        self.editing_workspace_config = false;
        self.command_palette_open = false;
        self.project_action_modal_open = false;
        self.message_preview_modal_open = false;
        self.import_wizard_open = false;
        self.glossary_wizard_open = false;
        self.toolbar_search_open = false;
        self.toolbar_search_rows.clear();
        self.toolbar_search_selected_ix = None;
        self.model.close_all();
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
        self.persist_session(cx);
        self.hide_all_panels_for_launch();
        self.sync_window_title_and_menus(window, cx);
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
            Some(ActiveDocument::Glossary { glossary_id }) => {
                self.load_glossary_into_view(proj_ix, &glossary_id, cx);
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
        self.sync_window_title_and_menus(window, cx);
        cx.notify();
    }

    fn has_active_protected_glossary(&self, root: &Path) -> bool {
        if self.database_missing || (self.is_persist_disabled() && self.db_path.is_none()) {
            return false;
        }
        self.open_translation_store()
            .ok()
            .and_then(|store| store.protected_term_matcher_for_project(root).ok())
            .is_some_and(|matcher| !matcher.is_empty())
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
        let has_protected = self.has_active_protected_glossary(&root_dir);
        self.project_summary.update(cx, |view, cx| {
            view.set_has_protected_glossary(has_protected);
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

    fn sync_workspace_summary_view(
        &mut self,
        workspace_ix: usize,
        reset_filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.model.workspaces.get(workspace_ix) else {
            return;
        };
        let ws_name = ws.name.clone();
        let ws_root = ws.root_dir.clone();
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);

        let mut to_compile = Vec::new();
        let mut slices = Vec::with_capacity(member_indices.len());
        for proj_ix in member_indices {
            let Some(proj) = self.model.projects.get(proj_ix) else {
                continue;
            };
            if proj.is_configured
                && proj.report.is_none()
                && !self.is_project_ai_running(&proj.config_path)
            {
                to_compile.push(proj_ix);
            }
            slices.push(WorkspaceProjectSlice {
                project_ix: proj_ix,
                project_name: proj.config.project.name.clone(),
                project_root: proj.root_dir.clone(),
                source_format: proj.config.project.source_format,
                source_locale: proj.config.project.source_locale.clone(),
                target_count: proj.config.targets.len(),
                compile_status: proj.status,
                summary: self.model.status_summary_for_project(proj_ix).cloned(),
            });
        }

        let has_protected = self.has_active_protected_glossary(&ws_root);
        self.project_summary.update(cx, |view, cx| {
            view.set_has_protected_glossary(has_protected);
            view.sync_workspace(ws_name, ws_root, slices, reset_filters, window, cx);
        });

        for proj_ix in to_compile {
            self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
        }
    }

    fn open_workspace_overview(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if workspace_ix >= self.model.workspaces.len() {
            return;
        }
        if self
            .model
            .workspaces
            .get(workspace_ix)
            .is_some_and(|w| w.config_error.is_some())
        {
            self.open_workspace_config_editor(
                workspace_ix,
                Some(ConfigEditorMode::Toml),
                window,
                cx,
            );
            return;
        }
        let switched = self.model.active_workspace_summary_ix != Some(workspace_ix);
        self.editing_workspace_config = false;
        self.model.set_active_workspace_summary(workspace_ix);
        self.sync_workspace_summary_view(workspace_ix, switched, window, cx);
        self.sync_tree_selection_to_active_doc(cx);
        cx.notify();
    }

    fn open_workspace_config_editor(
        &mut self,
        workspace_ix: usize,
        mode: Option<ConfigEditorMode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg_path) = self
            .model
            .workspaces
            .get(workspace_ix)
            .map(|w| w.config_path.clone())
        else {
            return;
        };
        self.ensure_editor_visible(cx);
        let effective_mode = mode.unwrap_or(self.settings.config_editor_mode);
        self.model.set_active_workspace_summary(workspace_ix);
        self.workspace_config_editor.update(cx, |editor, cx| {
            editor.load_workspace(workspace_ix, &cfg_path, effective_mode, window, cx);
        });
        self.editing_workspace_config = true;
        self.sync_tree_selection_to_active_doc(cx);
        cx.notify();
    }

    fn on_project_summary_event(
        &mut self,
        _view: &Entity<ProjectSummaryView>,
        event: &ProjectSummaryEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProjectSummaryEvent::JumpToSpan { project_ix, span } => {
                if let Some(proj_ix) = *project_ix {
                    self.focus_project_from_tree(proj_ix, false, window, cx);
                }
                self.model.clear_workspace_summary();
                self.jump_to_span(span, window, cx);
            }
            ProjectSummaryEvent::OpenConfig => {
                self.ensure_editor_visible(cx);
                self.model.clear_workspace_summary();
                if let Some(cfg_path) = self.model.active_project().map(|p| p.config_path.clone()) {
                    self.load_file_into_editor(&cfg_path, window, cx);
                    self.sync_tree_selection_to_active_doc(cx);
                    self.persist_session(cx);
                }
            }
            ProjectSummaryEvent::OpenWorkspaceConfig => {
                if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                    self.open_workspace_config_editor(ws_ix, None, window, cx);
                }
            }
            ProjectSummaryEvent::PreviewMessage { project_ix, key } => {
                self.open_message_preview(*project_ix, key, window, cx);
            }
            ProjectSummaryEvent::DoNotTranslate {
                project_ix,
                key,
                source_preview,
            } => {
                self.add_message_to_protected_glossary(
                    *project_ix,
                    key,
                    source_preview,
                    window,
                    cx,
                );
            }
            ProjectSummaryEvent::DeleteMessage { project_ix, key } => {
                self.open_delete_message_dialog(*project_ix, key.clone(), window, cx);
            }
        }
    }

    /// Jumps to a diagnostic's primary span, falling back to its first related definition span.
    pub fn jump_to_diagnostic(
        &mut self,
        diag: &polyglot_lib::CompilerDiagnostic,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(span) = diag.primary_span().or_else(|| {
            diag.related
                .iter()
                .find(|r| r.span.file.is_some())
                .map(|r| r.span.clone())
        }) {
            self.jump_to_span(&span, window, cx);
        }
    }

    /// Jumps the source editor to the given [`SpanInfo`], loading the file and focusing the editor.
    pub fn jump_to_span(&mut self, span: &SpanInfo, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .model
            .active_project()
            .and_then(|proj| crate::project_summary::resolve_span_path(&proj.root_dir, span))
            .or_else(|| span.file.clone())
        else {
            return;
        };
        if !path.is_file() {
            warn!(path = %path.display(), "jump_to_span target file does not exist");
            return;
        }
        self.ensure_editor_visible(cx);
        let already_open = !self.model.is_viewing_output()
            && self.model.active_workspace_summary_ix.is_none()
            && self
                .model
                .active_file()
                .is_some_and(|active| active == path.as_path());
        if !already_open {
            self.load_file_into_editor(&path, window, cx);
        }
        if span.line.is_some()
            && path.file_name().is_some_and(|n| n == "polyglot.toml")
            && self.effective_config_editor_mode() == ConfigEditorMode::Gui
        {
            self.set_config_editor_mode(ConfigEditorMode::Toml, window, cx);
        }
        if let Some(line) = span.line {
            let row = line.saturating_sub(1) as u32;
            let col = span.column.unwrap_or(1).saturating_sub(1) as u32;
            self.source_editor.update(cx, |editor, cx| {
                editor.set_cursor_position(EditorPosition::new(row, col), window, cx);
                editor.focus(window, cx);
            });
        } else {
            self.source_editor.update(cx, |editor, cx| {
                editor.focus(window, cx);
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
            TreeNodeKind::GlossariesRoot { project_ix } => {
                let p = self.model.projects.get(*project_ix)?;
                Some(format!(
                    "gloss-root:{}",
                    canonical_config_key(&p.config_path).display()
                ))
            }
            TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix } => {
                let ws = self.model.workspaces.get(*workspace_ix)?;
                Some(format!(
                    "ws-gloss-root:{}",
                    canonical_config_key(&ws.root_dir).display()
                ))
            }
            TreeNodeKind::GlossaryItem { .. } | TreeNodeKind::WorkspaceGlossaryItem { .. } => None,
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
            TreeNodeKind::SourceFile { .. } | TreeNodeKind::OutputFile { .. } => None,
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
                if node.children.is_empty() {
                    self.tree_expanded_state.remove(&key);
                } else if let Some(&saved) = self.tree_expanded_state.get(&key) {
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
        if self.show_history {
            self.schedule_history_refresh(HistoryRefreshReason::Navigation, cx);
        }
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
        if let Some(active_ws_ix) = self.model.active_workspace_summary_ix {
            return self.node_meta.iter().find_map(|(id, kind)| {
                matches!(kind, TreeNodeKind::WorkspaceRoot { workspace_ix } if *workspace_ix == active_ws_ix)
                    .then(|| id.clone())
            });
        }
        let active_proj_ix = self.model.active_project_ix?;
        match self.model.active_doc()? {
            ActiveDocument::ProjectSummary => self.node_meta.iter().find_map(|(id, kind)| {
                matches!(kind, TreeNodeKind::ProjectRoot { project_ix } if *project_ix == active_proj_ix)
                    .then(|| id.clone())
            }),
            ActiveDocument::Source {
                path: active_file, ..
            } => {
                if active_file
                    .file_name()
                    .is_some_and(|n| n == "polyglot.toml")
                {
                    self.node_meta.iter().find_map(|(id, kind)| {
                        matches!(kind, TreeNodeKind::ProjectRoot { project_ix } if *project_ix == active_proj_ix)
                            .then(|| id.clone())
                    })
                } else {
                    self.node_meta.iter().find_map(|(id, kind)| match kind {
                        TreeNodeKind::SourceFile {
                            project_ix, path, ..
                        } if *project_ix == active_proj_ix && path == active_file => {
                            Some(id.clone())
                        }
                        _ => None,
                    })
                }
            }
            ActiveDocument::Glossary { glossary_id } => {
                let target_id = format!("glossary:{active_proj_ix}:{glossary_id}");
                self.node_meta
                    .contains_key(&target_id)
                    .then_some(target_id)
            }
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
        self.flush_pending_source_save();
        self.model.clear_workspace_summary();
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
        self.history_panel.update(cx, |panel, cx| {
            panel.set_readonly(locked, cx);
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

    fn on_workspace_config_editor_event(
        &mut self,
        _state: &Entity<WorkspaceConfigEditorView>,
        event: &WorkspaceConfigEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            WorkspaceConfigEditorEvent::Close => {
                if self
                    .model
                    .active_workspace_summary_ix
                    .and_then(|ix| self.model.workspaces.get(ix))
                    .is_some_and(|w| w.config_error.is_some())
                {
                    return;
                }
                self.editing_workspace_config = false;
                if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                    self.sync_workspace_summary_view(ws_ix, false, window, cx);
                }
                cx.notify();
            }
            WorkspaceConfigEditorEvent::Changed {
                workspace_ix,
                config_path,
                config,
            } => {
                let toml_text = match config.to_toml_string() {
                    Ok(text) => text,
                    Err(err) => {
                        self.workspace_config_editor.update(cx, |ed, cx| {
                            ed.set_validation_error(Some(err.to_string()), cx);
                        });
                        return;
                    }
                };
                self.last_self_save = Some((config_path.clone(), Instant::now()));
                if let Err(err) = self.model.save_file(config_path, &toml_text) {
                    self.workspace_config_editor.update(cx, |ed, cx| {
                        ed.set_validation_error(Some(err.to_string()), cx);
                    });
                    return;
                }
                self.workspace_config_editor.update(cx, |ed, cx| {
                    ed.sync_toml_text(toml_text, window, cx);
                });
                self.apply_workspace_config_reload(*workspace_ix, window, cx);
            }
            WorkspaceConfigEditorEvent::TomlChanged {
                workspace_ix,
                config_path,
                content,
            } => {
                self.last_self_save = Some((config_path.clone(), Instant::now()));
                if let Err(err) = self.model.save_file(config_path, content) {
                    self.workspace_config_editor.update(cx, |ed, cx| {
                        ed.set_validation_error(Some(err.to_string()), cx);
                    });
                    return;
                }
                self.apply_workspace_config_reload(*workspace_ix, window, cx);
            }
        }
    }

    fn apply_workspace_config_reload(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.model.reload_workspace(workspace_ix) {
            Ok(new_indices) => {
                self.workspace_config_editor.update(cx, |ed, cx| {
                    ed.set_validation_error(None, cx);
                });
                self.refresh_tree(cx);
                self.rebuild_watchers(window, cx);
                self.persist_session(cx);
                self.sync_workspace_summary_view(workspace_ix, false, window, cx);
                for proj_ix in new_indices {
                    if self
                        .model
                        .projects
                        .get(proj_ix)
                        .is_some_and(|p| p.is_configured)
                    {
                        self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
                    }
                }
                cx.notify();
            }
            Err(err) => {
                self.workspace_config_editor.update(cx, |ed, cx| {
                    ed.set_validation_error(Some(err.to_string()), cx);
                });
                self.refresh_tree(cx);
                cx.notify();
            }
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
                let newly_added_locales =
                    seed_new_target_locales(&project_root, draft, &prev_locales);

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
                    if let Some(last_new_locale) = newly_added_locales.last() {
                        self.trigger_auto_translate_for_project(
                            project_ix,
                            last_new_locale,
                            window,
                            cx,
                        );
                    }
                } else {
                    cx.notify();
                }
            }
        }
    }

    fn add_target_locale(
        &mut self,
        project_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.add_target_locale_inner(project_ix, locale.clone(), true, window, cx) {
            self.trigger_auto_translate_for_project(project_ix, &locale, window, cx);
        }
    }

    fn save_project_draft_config(
        &mut self,
        project_ix: usize,
        config_path: &Path,
        draft: &polyglot_lib::PolyglotConfigDraft,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let toml_text = match draft.to_toml_string() {
            Ok(text) => text,
            Err(err) => {
                error!(error = %err, file = %config_path.display(), "failed to serialize polyglot.toml");
                if let Some(proj) = self.model.projects.get_mut(project_ix) {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
                cx.notify();
                return None;
            }
        };

        self.last_self_save = Some((config_path.to_path_buf(), Instant::now()));
        if let Err(err) = self.model.save_file(config_path, &toml_text) {
            error!(error = %err, file = %config_path.display(), "failed to save polyglot.toml");
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return None;
        }
        Some(toml_text)
    }

    fn sync_open_config_file_editor(
        &mut self,
        config_path: &Path,
        toml_text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.active_file().is_some_and(|p| p == config_path) {
            self.last_synced_source_text = Some((config_path.to_path_buf(), toml_text.clone()));
            self.source_editor.update(cx, |editor, cx| {
                editor.set_highlighter(PolyglotLanguage::Toml.as_str(), cx);
                editor.set_value(toml_text, window, cx);
            });
            self.config_editor.update(cx, |cfg, cx| {
                cfg.load_from_path(config_path, window, cx);
            });
            self.sync_config_editor_readonly(cx);
        }
    }

    fn notify_language_added(
        &self,
        project_ix: usize,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_name = self
            .build_project_option(project_ix, 0)
            .map(|p| p.display_name)
            .unwrap_or_default();
        let language_label = format_language_notification_label(locale);
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_LANGUAGE_ADDED_BODY,
                &[
                    ("language", language_label.as_str().into()),
                    ("project", project_name.as_str().into()),
                ],
            ))
            .title(t(keys::NOTIFICATION_LANGUAGE_ADDED_TITLE)),
            cx,
        );
    }

    fn schedule_post_locale_compile(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    fn add_target_locale_inner(
        &mut self,
        project_ix: usize,
        locale: String,
        notify_user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((project_root, config_path, mut draft)) = self
            .model
            .projects
            .get(project_ix)
            .map(|p| (p.root_dir.clone(), p.config_path.clone(), p.draft.clone()))
        else {
            return false;
        };

        if self.is_project_ai_running(&config_path) {
            return false;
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
            return false;
        }

        draft.project.locales.push(locale.clone());

        let Some(toml_text) = self.save_project_draft_config(project_ix, &config_path, &draft, cx)
        else {
            return false;
        };

        if let Ok(validated_cfg) = draft.try_into_config()
            && let Err(err) = seed_target_locale_from_source(&project_root, &validated_cfg, &locale)
        {
            warn!(
                error = %err,
                locale = %locale,
                "failed to seed target locale files from source"
            );
        }

        self.sync_open_config_file_editor(&config_path, toml_text, window, cx);
        let _ = self.model.reload_project(project_ix);
        self.refresh_tree(cx);
        self.rebuild_watchers(window, cx);

        if notify_user {
            self.notify_language_added(project_ix, &locale, window, cx);
        }

        self.schedule_post_locale_compile(project_ix, window, cx);
        true
    }

    fn add_target_locale_to_workspace(
        &mut self,
        workspace_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let member_indices = self.model.workspace_member_project_indices(workspace_ix);
        let mut added_projects = Vec::new();
        for proj_ix in member_indices {
            let is_configured = self
                .model
                .projects
                .get(proj_ix)
                .is_some_and(|p| p.is_configured);
            if is_configured
                && self.add_target_locale_inner(proj_ix, locale.clone(), false, window, cx)
            {
                added_projects.push(proj_ix);
            }
        }
        if !added_projects.is_empty() {
            let ws_name = self
                .model
                .workspaces
                .get(workspace_ix)
                .map(|w| w.name.clone())
                .unwrap_or_default();
            let language_label = format_language_notification_label(&locale);
            window.push_notification(
                Notification::success(tf(
                    keys::NOTIFICATION_LANGUAGE_ADDED_BODY,
                    &[
                        ("language", language_label.as_str().into()),
                        ("project", ws_name.as_str().into()),
                    ],
                ))
                .title(t(keys::NOTIFICATION_LANGUAGE_ADDED_TITLE)),
                cx,
            );
        }
        if self.model.active_workspace_summary_ix == Some(workspace_ix) {
            self.sync_workspace_summary_view(workspace_ix, false, window, cx);
        }
        if !added_projects.is_empty() {
            self.trigger_auto_translate_for_workspace(
                workspace_ix,
                &locale,
                &added_projects,
                window,
                cx,
            );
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

        let project_name = self
            .build_project_option(project_ix, 0)
            .map(|p| p.display_name)
            .unwrap_or_default();
        let target_label = target_format_label(format);
        window.push_notification(
            Notification::success(tf(
                keys::NOTIFICATION_TARGET_ADDED_BODY,
                &[
                    ("target", target_label.as_str().into()),
                    ("project", project_name.as_str().into()),
                ],
            ))
            .title(t(keys::NOTIFICATION_TARGET_ADDED_TITLE)),
            cx,
        );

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

    /// Opens a compiled output file in the center editor, revealing the editor if hidden.
    fn open_output_in_editor(
        &mut self,
        target_ix: usize,
        file_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_editor_visible(cx);
        self.load_output_into_editor(target_ix, file_ix, window, cx);
    }

    fn load_output_into_editor(
        &mut self,
        target_ix: usize,
        file_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model.clear_workspace_summary();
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

        if active_file
            .file_name()
            .is_some_and(|n| n == "polyglot.toml")
        {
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
            if self
                .model
                .projects
                .get(project_ix)
                .is_some_and(|p| p.is_configured)
            {
                if let Some(proj) = self.model.projects.get_mut(project_ix) {
                    proj.status = CompileStatus::Dirty;
                }
                self.schedule_compile(
                    project_ix,
                    Duration::from_millis(COMPILE_DEBOUNCE_MS),
                    window,
                    cx,
                );
                self.schedule_db_sync(&[project_ix], window, cx);
            }
            cx.notify();
            return;
        }

        if let Some(proj) = self.model.projects.get_mut(project_ix)
            && proj.is_configured
        {
            proj.status = CompileStatus::Dirty;
        }
        self.schedule_debounced_source_save(active_file, text, project_ix, window, cx);
        cx.notify();
    }

    fn flush_pending_source_save(&mut self) {
        self.source_save_task = None;
        let Some((path, text, _proj_ix)) = self.pending_source_save.take() else {
            return;
        };
        self.last_self_save = Some((path.clone(), Instant::now()));
        if let Err(err) = write_text_file_atomic(&path, &text) {
            error!(error = %err, file = %path.display(), "failed to flush pending source save");
        }
    }

    fn schedule_debounced_source_save(
        &mut self,
        path: PathBuf,
        text: String,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_source_save = Some((path, text, project_ix));
        self.source_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SOURCE_SAVE_DEBOUNCE_MS))
                .await;
            let pending = this
                .update(cx, |studio, _| {
                    let item = studio.pending_source_save.take()?;
                    studio.last_self_save = Some((item.0.clone(), Instant::now()));
                    Some(item)
                })
                .ok()
                .flatten();
            let Some((save_path, save_text, proj_ix)) = pending else {
                return;
            };
            let write_path = save_path.clone();
            let write_res = cx
                .background_executor()
                .spawn(async move { write_text_file_atomic(&write_path, &save_text) })
                .await;
            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_debounced_source_save(save_path, proj_ix, write_res, window, cx);
            });
        }));
    }

    fn finish_debounced_source_save(
        &mut self,
        path: PathBuf,
        project_ix: usize,
        write_res: std::io::Result<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = write_res {
            error!(error = %err, file = %path.display(), "auto-save failed");
            if let Some(proj) = self.model.projects.get_mut(project_ix) {
                proj.last_compile_error = Some(err.to_string());
                proj.status = CompileStatus::Errors(1);
            }
            cx.notify();
            return;
        }
        if self
            .model
            .projects
            .get(project_ix)
            .is_some_and(|p| p.is_configured)
        {
            self.schedule_compile(project_ix, Duration::ZERO, window, cx);
            self.schedule_db_sync(&[project_ix], window, cx);
        }
        cx.notify();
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
        if proj.is_missing || !proj.root_dir.exists() || !proj.config_path.is_file() {
            self.reconcile_missing_projects(window, cx);
            return;
        }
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
                studio.apply_compile_task_result(&project_key_for_task, result, window, cx);
            });
        });

        self.compile_tasks.insert(project_key, task);
    }

    fn apply_compile_task_result(
        &mut self,
        project_key: &Path,
        result: anyhow::Result<(polyglot_lib::PolyglotConfig, polyglot_lib::BuildReport)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.project_index_by_key(project_key) else {
            return;
        };
        match result {
            Ok((cfg, report)) => {
                self.model.apply_compile_result(ix, cfg, report);
                self.restore_pending_output_selection(project_key, ix);
                self.refresh_tree(cx);
                if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                    if self
                        .model
                        .workspace_member_project_indices(ws_ix)
                        .contains(&ix)
                    {
                        self.sync_workspace_summary_view(ws_ix, false, window, cx);
                    }
                } else if self.model.active_project_ix == Some(ix) {
                    self.sync_project_summary_view(false, window, cx);
                    if self.model.is_viewing_output() {
                        self.sync_active_output_editor(window, cx);
                    }
                }
            }
            Err(err) => {
                if self.reconcile_missing_projects(window, cx) {
                    return;
                }
                if let Some(proj) = self.model.projects.get_mut(ix) {
                    proj.last_compile_error = Some(err.to_string());
                    proj.status = CompileStatus::Errors(1);
                }
                if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                    if self
                        .model
                        .workspace_member_project_indices(ws_ix)
                        .contains(&ix)
                    {
                        self.sync_workspace_summary_view(ws_ix, false, window, cx);
                    }
                } else if self.model.active_project_ix == Some(ix) {
                    self.sync_project_summary_view(false, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn restore_pending_output_selection(&mut self, project_key: &Path, ix: usize) {
        let Some((target_id, rel_path)) = self.pending_output_restore.remove(project_key) else {
            return;
        };
        let Some(proj) = self.model.projects.get_mut(ix) else {
            return;
        };
        let Some(report) = proj.report.as_ref() else {
            return;
        };
        let found = report.targets.iter().enumerate().find_map(|(ti, t)| {
            if t.target_id != target_id {
                return None;
            }
            t.files
                .iter()
                .position(|f| f.relative_path == rel_path)
                .map(|fi| (ti, fi))
        });
        if let Some((t_ix, f_ix)) = found {
            proj.set_active_output(t_ix, f_ix);
        }
    }

    fn rebuild_watchers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_persist_disabled() || self.model.projects.is_empty() {
            self._watcher = None;
            self.watch_task = None;
            return;
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<PathBuf>();

        let mut watched_dirs = HashSet::new();
        for proj in &self.model.projects {
            watched_dirs.insert(proj.root_dir.clone());
            watched_dirs.insert(canonical_config_key(&proj.root_dir));
            let proj_glossaries = proj
                .root_dir
                .join(proj.config.project.effective_glossaries_dir());
            watched_dirs.insert(proj_glossaries.clone());
            watched_dirs.insert(canonical_config_key(&proj_glossaries));
            if let Some(parent) = proj.root_dir.parent() {
                watched_dirs.insert(parent.to_path_buf());
                watched_dirs.insert(canonical_config_key(parent));
            }
        }
        for ws in &self.model.workspaces {
            watched_dirs.insert(ws.root_dir.clone());
            watched_dirs.insert(canonical_config_key(&ws.root_dir));
            let ws_glossaries = workspace_glossaries_dir(&ws.root_dir, &ws.config_path);
            watched_dirs.insert(ws_glossaries.clone());
            watched_dirs.insert(canonical_config_key(&ws_glossaries));
        }

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
            forward_watched_event(res, &watched_dirs, &tx);
        });

        match watcher_res {
            Ok(mut watcher) => {
                let mut watched_non_recursive = HashSet::new();
                for proj in &self.model.projects {
                    if let Some(parent) = proj.root_dir.parent()
                        && parent.exists()
                        && watched_non_recursive.insert(parent.to_path_buf())
                    {
                        let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
                    }
                    if proj.root_dir.exists() && watched_non_recursive.insert(proj.root_dir.clone())
                    {
                        let _ = watcher.watch(&proj.root_dir, RecursiveMode::NonRecursive);
                    }
                    if proj.is_missing {
                        continue;
                    }
                    let source_dir = proj.root_dir.join(&proj.config.project.source_dir);
                    if source_dir.exists() {
                        let _ = watcher.watch(&source_dir, RecursiveMode::Recursive);
                    }
                    let proj_glossaries = proj
                        .root_dir
                        .join(proj.config.project.effective_glossaries_dir());
                    if proj_glossaries.exists()
                        && watched_non_recursive.insert(proj_glossaries.clone())
                    {
                        let _ = watcher.watch(&proj_glossaries, RecursiveMode::NonRecursive);
                    }
                    if proj.config_path.exists() {
                        let _ = watcher.watch(&proj.config_path, RecursiveMode::NonRecursive);
                    }
                }
                for ws in &self.model.workspaces {
                    if ws.root_dir.exists() && watched_non_recursive.insert(ws.root_dir.clone()) {
                        let _ = watcher.watch(&ws.root_dir, RecursiveMode::NonRecursive);
                    }
                    let ws_glossaries = workspace_glossaries_dir(&ws.root_dir, &ws.config_path);
                    if ws_glossaries.exists() && watched_non_recursive.insert(ws_glossaries.clone())
                    {
                        let _ = watcher.watch(&ws_glossaries, RecursiveMode::NonRecursive);
                    }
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
                let batch = collect_watcher_batch(first_path, &mut rx);

                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.handle_watched_paths_batch(batch, window, cx);
                });
            }
        }));
    }

    /// Checks all open projects on disk and marks any whose folder or `polyglot.toml` has
    /// disappeared as missing (pruning tree children, stopping AI/compiles, and updating views).
    pub fn check_missing_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.reconcile_missing_projects(window, cx)
    }

    fn init_default_database_watcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_persist_disabled() {
            return;
        }
        let Ok(db_path) = polyglot_lib::default_db_path() else {
            return;
        };
        if !db_path.is_file()
            && let Err(err) = TranslationStore::open_at(&db_path)
        {
            warn!(
                error = %err,
                path = %db_path.display(),
                "failed to initialize local SQLite database on startup"
            );
        }
        self.watch_database_at(db_path, window, cx);
    }

    /// Starts watching the SQLite database file and its containing directory for deletion.
    pub fn watch_database_at(
        &mut self,
        db_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.db_known_present = db_path.is_file();
        self.db_path = Some(db_path);
        self.rebuild_db_watcher(window, cx);
    }

    fn clear_db_sync_state(&mut self) {
        self.db_sync_queue.clear();
        self.db_sync_progress = DbSyncProgress::default();
        self.db_sync_task = None;
    }

    /// Schedules asynchronous background synchronization of one or more open projects into the
    /// local SQLite database so indexing never blocks the main UI thread.
    pub fn schedule_db_sync(
        &mut self,
        project_indices: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.database_missing || (self.is_persist_disabled() && self.db_path.is_none()) {
            return;
        }
        let mut added = 0usize;
        for &proj_ix in project_indices {
            let Some(proj) = self.model.projects.get(proj_ix) else {
                continue;
            };
            if !proj.is_configured || proj.is_missing {
                continue;
            }
            let workspace_root = self
                .workspace_for_project(proj_ix)
                .and_then(|ws_ix| self.model.workspaces.get(ws_ix))
                .map(|ws| ws.root_dir.clone());
            let job = DbSyncJob {
                project_key: canonical_config_key(&proj.config_path),
                project_name: proj.config.project.name.clone(),
                root_dir: proj.root_dir.clone(),
                config: proj.config.clone(),
                workspace_root,
            };
            if let Some(existing) = self
                .db_sync_queue
                .iter_mut()
                .find(|q| q.project_key == job.project_key)
            {
                *existing = job;
            } else {
                self.db_sync_queue.push_back(job);
                added += 1;
            }
        }
        if added == 0 {
            return;
        }
        if self.db_sync_progress.active {
            self.db_sync_progress.total += added;
            cx.notify();
        } else {
            self.db_sync_progress = DbSyncProgress {
                active: true,
                completed: 0,
                total: self.db_sync_queue.len(),
                current_project: None,
            };
            self.pump_db_sync_queue(window, cx);
        }
    }

    fn pump_db_sync_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.database_missing {
            self.clear_db_sync_state();
            cx.notify();
            return;
        }
        let Some(job) = self.db_sync_queue.pop_front() else {
            self.db_sync_progress = DbSyncProgress::default();
            self.db_sync_task = None;
            self.refresh_tree(cx);
            self.glossary_view.update(cx, |view, cx| view.reload(cx));
            self.refresh_statuses_for_glossary_change(window, cx);
            self.invalidate_history_cache();
            self.schedule_history_refresh(HistoryRefreshReason::DataChanged, cx);
            cx.notify();
            return;
        };
        self.db_sync_progress.current_project = Some(job.project_name.clone());
        cx.notify();

        let db_path = self.db_path.clone();
        self.db_sync_task = Some(cx.spawn_in(window, async move |this, cx| {
            let root_dir = job.root_dir;
            let config = job.config;
            let workspace_root = job.workspace_root;
            let res = cx
                .background_spawn(async move {
                    let mut store = match db_path.as_deref() {
                        Some(path) => TranslationStore::open_at(path),
                        None => TranslationStore::open_default(),
                    }?;
                    if let Some(ws_root) = workspace_root.as_deref() {
                        let ws_glossaries =
                            workspace_glossaries_dir(ws_root, &ws_root.join("polyglot.toml"));
                        let _ = store.sync_workspace_glossaries_from_disk(ws_root, &ws_glossaries);
                    }
                    store.sync_project_from_disk(&root_dir, &config)
                })
                .await;
            if let Err(err) = res {
                warn!(error = %err, "background database sync failed");
            }
            let _ = this.update_in(cx, |studio, window, cx| {
                if studio.database_missing {
                    studio.clear_db_sync_state();
                    cx.notify();
                    return;
                }
                studio.db_sync_progress.completed += 1;
                studio.pump_db_sync_queue(window, cx);
            });
        }));
    }

    fn rebuild_db_watcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_persist_disabled() {
            self._db_watcher = None;
            self.db_watch_task = None;
            return;
        }
        let Some(db_path) = self.db_path.clone() else {
            self._db_watcher = None;
            self.db_watch_task = None;
            return;
        };
        let (tx, mut rx) = mpsc::unbounded_channel::<()>();
        let watched_targets = db_watch_target_set(&db_path);

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
            forward_db_watched_event(res, &watched_targets, &tx);
        });

        match watcher_res {
            Ok(mut watcher) => {
                register_db_watch_paths(&mut watcher, &db_path);
                self._db_watcher = Some(watcher);
            }
            Err(err) => {
                warn!(error = %err, "failed to initialize database filesystem watcher");
                self._db_watcher = None;
                self.db_watch_task = None;
                return;
            }
        }

        self.db_watch_task = Some(cx.spawn_in(window, async move |this, cx| {
            while rx.recv().await.is_some() {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                while rx.try_recv().is_ok() {}

                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.handle_db_watcher_event(window, cx);
                });
            }
        }));
    }

    fn handle_db_watcher_event(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reconcile_database_presence(window, cx) {
            self.invalidate_history_cache();
            self.schedule_history_refresh(HistoryRefreshReason::DataChanged, cx);
        }
    }

    /// Checks whether the watched SQLite database has been deleted since it was last seen.
    ///
    /// When deletion is detected, closes all open projects from the UI views and overtakes the
    /// entire application window with the database-missing screen until the database is
    /// re-initialized.
    pub fn check_database_deleted(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.reconcile_database_presence(window, cx)
    }

    fn reconcile_database_presence(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(db_path) = self.db_path.clone() else {
            return false;
        };
        if db_path.is_file() {
            if !self.db_known_present || self.database_missing {
                self.db_known_present = true;
                self.database_missing = false;
                self.db_reinit_error = None;
                self.rebuild_db_watcher(window, cx);
                cx.notify();
            }
            return false;
        }
        if !self.db_known_present {
            return false;
        }
        self.db_known_present = false;
        self.database_missing = true;
        self.db_reinit_error = None;
        warn!(
            path = %db_path.display(),
            "local SQLite database was deleted while the app was running"
        );
        window.close_dialog(cx);
        self.close_all_projects(window, cx);
        self.rebuild_db_watcher(window, cx);
        cx.notify();
        true
    }

    fn reinitialize_database(
        &mut self,
        db_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match TranslationStore::open_at(db_path) {
            Ok(_store) => {
                self.db_known_present = true;
                self.database_missing = false;
                self.db_reinit_error = None;
                self.rebuild_db_watcher(window, cx);
                window.push_notification(t(keys::NOTIFICATION_DB_REINITIALIZED), cx);
                cx.notify();
            }
            Err(err) => {
                warn!(
                    error = %err,
                    path = %db_path.display(),
                    "failed to re-initialize local SQLite database"
                );
                self.db_reinit_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn render_database_missing_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        let db_path = self.db_path.clone();
        let error_msg = self.db_reinit_error.clone();
        v_flex()
            .id("database-missing-screen")
            .test_support()
            .accessibility_id("database-missing.screen")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.close_current_window(window, cx);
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
            .child(TitleBar::new().w_full())
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .child(
                        v_flex()
                            .max_w(px(460.))
                            .items_center()
                            .gap_4()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(px(40.))
                                    .text_color(cx.theme().warning),
                            )
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_center()
                                    .text_color(cx.theme().foreground)
                                    .child(t(keys::DIALOG_DB_DELETED_TITLE)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_center()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::DIALOG_DB_DELETED_BODY)),
                            )
                            .when_some(error_msg, |col, err| {
                                col.child(
                                    div()
                                        .w_full()
                                        .px_3()
                                        .py_2()
                                        .rounded(px(6.))
                                        .bg(cx.theme().danger.opacity(0.12))
                                        .border_1()
                                        .border_color(cx.theme().danger.opacity(0.4))
                                        .text_xs()
                                        .text_color(cx.theme().danger)
                                        .child(err),
                                )
                            })
                            .child(
                                h_flex().pt_2().gap_2().child(with_tooltip(
                                    "db-deleted-reinit-tip",
                                    t(keys::TOOLTIP_DIALOG_DB_DELETED_REINIT),
                                    Button::new("db-deleted-reinit-btn")
                                        .accessibility_id("database-missing.reinit")
                                        .accessibility_label(t(keys::DIALOG_DB_DELETED_REINIT_BTN))
                                        .primary()
                                        .label(t(keys::DIALOG_DB_DELETED_REINIT_BTN))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(path) = db_path.clone() {
                                                this.reinitialize_database(&path, window, cx);
                                            }
                                        })),
                                )),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn reconcile_missing_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut newly_missing = Vec::new();
        let mut newly_restored = Vec::new();
        for (ix, proj) in self.model.projects.iter().enumerate() {
            let exists = proj.root_dir.exists() && proj.config_path.is_file();
            if !proj.is_missing && !exists {
                newly_missing.push((ix, canonical_config_key(&proj.config_path)));
            } else if proj.is_missing && exists {
                newly_restored.push(ix);
            }
        }
        if newly_missing.is_empty() && newly_restored.is_empty() {
            return false;
        }
        let mut stop_ai = false;
        for (ix, key) in &newly_missing {
            self.model.mark_project_missing(*ix);
            self.compile_tasks.remove(key);
            if self.ai_session.streaming && self.ai_session.active_target_keys.contains(key) {
                stop_ai = true;
            }
        }
        if stop_ai {
            self.finish_ai_session(true, window, cx);
        }
        for &ix in &newly_restored {
            self.restore_reappeared_project(ix, window, cx);
        }
        self.refresh_tree(cx);
        self.rebuild_watchers(window, cx);
        if let Some(ws_ix) = self.model.active_workspace_summary_ix {
            self.sync_workspace_summary_view(ws_ix, false, window, cx);
        }
        cx.notify();
        true
    }

    fn restore_reappeared_project(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.reload_project(project_ix).is_err() {
            return;
        }
        if let Some(proj) = self.model.projects.get_mut(project_ix) {
            if proj.is_configured {
                proj.set_active_project_summary();
            } else {
                let cfg = proj.config_path.clone();
                proj.set_active_source(cfg, None);
            }
        }
        if self.model.active_project_ix == Some(project_ix)
            && self.model.active_workspace_summary_ix.is_none()
        {
            self.activate_project_ui_with_tree(project_ix, false, window, cx);
        }
        self.schedule_compile(project_ix, Duration::from_millis(20), window, cx);
        self.schedule_db_sync(&[project_ix], window, cx);
    }

    fn handle_watched_paths_batch(
        &mut self,
        batch: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reconcile_missing_projects(window, cx);
        let mut projects_to_compile = Vec::new();
        let mut workspace_glossary_syncs: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut need_watcher_rebuild = false;
        for changed_path in batch {
            self.collect_workspace_glossary_watch_hit(
                &changed_path,
                &mut workspace_glossary_syncs,
                &mut need_watcher_rebuild,
            );
            let Some(proj_ix) = self.handle_watched_path_change(&changed_path, window, cx) else {
                continue;
            };
            if !projects_to_compile.contains(&proj_ix) {
                projects_to_compile.push(proj_ix);
            }
        }
        if need_watcher_rebuild {
            self.rebuild_watchers(window, cx);
        }
        if !workspace_glossary_syncs.is_empty() {
            self.sync_workspace_glossaries_async(workspace_glossary_syncs, window, cx);
        }
        self.schedule_db_sync(&projects_to_compile, window, cx);
        for proj_ix in projects_to_compile {
            self.schedule_compile(proj_ix, Duration::from_millis(20), window, cx);
        }
    }

    fn collect_workspace_glossary_watch_hit(
        &self,
        changed_path: &Path,
        syncs: &mut Vec<(PathBuf, PathBuf)>,
        need_watcher_rebuild: &mut bool,
    ) {
        let canon_changed = canonical_path_best_effort(changed_path);
        for ws in &self.model.workspaces {
            let ws_glossaries = workspace_glossaries_dir(&ws.root_dir, &ws.config_path);
            let canon_dir = canonical_path_best_effort(&ws_glossaries);
            if canon_changed == canon_dir || canon_changed.starts_with(&canon_dir) {
                if canon_changed == canon_dir {
                    *need_watcher_rebuild = true;
                }
                if !syncs.iter().any(|(root, _)| root == &ws.root_dir) {
                    syncs.push((ws.root_dir.clone(), ws_glossaries));
                }
            }
        }
    }

    fn sync_workspace_glossaries_async(
        &mut self,
        targets: Vec<(PathBuf, PathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.database_missing || (self.is_persist_disabled() && self.db_path.is_none()) {
            return;
        }
        let db_path = self.db_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let errors = cx
                .background_spawn(async move {
                    run_workspace_glossary_sync_batch(db_path.as_deref(), targets)
                })
                .await;
            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_workspace_glossary_sync(errors, window, cx);
            });
        })
        .detach();
    }

    fn finish_workspace_glossary_sync(
        &mut self,
        errors: Vec<(PathBuf, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (path, err) in errors {
            warn!(path = %path.display(), error = %err, "glossary sync error");
        }
        self.refresh_tree(cx);
        self.glossary_view.update(cx, |view, cx| view.reload(cx));
        self.refresh_statuses_for_glossary_change(window, cx);
        cx.notify();
    }

    fn handle_watched_path_change(
        &mut self,
        changed_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        if let Some((saved_path, saved_at)) = &self.last_self_save
            && saved_path == changed_path
            && saved_at.elapsed() < Duration::from_millis(600)
        {
            return None;
        }
        let proj_ix = self
            .model
            .projects
            .iter()
            .position(|p| changed_path.starts_with(&p.root_dir))?;
        let cfg_path = self.model.projects.get(proj_ix)?.config_path.clone();
        // Ignore events belonging to any project currently under AI control
        // (or inside its short post-turn FSEvents grace window).
        if self.is_project_watch_muted(&cfg_path) {
            return None;
        }
        let is_active_file = self
            .model
            .projects
            .get(proj_ix)
            .and_then(|p| p.active_file.as_deref())
            == Some(changed_path);
        if is_active_file
            && self.model.active_project_ix == Some(proj_ix)
            && !self.model.is_viewing_output()
        {
            self.load_file_into_editor(changed_path, window, cx);
        }
        let _ = self.model.reload_project(proj_ix);
        self.refresh_tree(cx);
        Some(proj_ix)
    }

    fn open_error_dialog(
        title: String,
        detail: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.open_dialog(cx, move |dialog, _, cx| {
            dialog.title(title.clone()).w(px(460.)).child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(detail.clone()),
            )
        });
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
                    studio.handle_open_project_dir(&dir, window, cx);
                });
            }
        })
        .detach();
    }

    fn handle_open_project_dir(&mut self, dir: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(err) = self.open_project_path(dir, window, cx) {
            warn!(error = %err, dir = %dir.display(), "failed to open project folder");
            let detail = if !dir.join("polyglot.toml").exists() {
                tf(
                    keys::DIALOG_OPEN_ERROR_MISSING_CONFIG,
                    &[("dir", dir.display().to_string().into())],
                )
            } else {
                err.to_string()
            };
            Self::open_error_dialog(t(keys::DIALOG_OPEN_ERROR_TITLE), detail, window, cx);
        }
        cx.notify();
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
                    studio.handle_new_project_dir(&dir, window, cx);
                });
            }
        })
        .detach();
    }

    fn scaffold_new_project_if_missing(
        &mut self,
        dir: &Path,
        config_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        if config_path.exists() {
            return Some(false);
        }
        match create_empty_project(dir) {
            Ok(_) => Some(true),
            Err(err) => {
                warn!(error = %err, dir = %dir.display(), "failed to scaffold new project");
                Self::open_error_dialog(
                    t(keys::DIALOG_NEW_PROJECT_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
                cx.notify();
                None
            }
        }
    }

    fn handle_new_project_dir(&mut self, dir: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let config_path = dir.join("polyglot.toml");
        let Some(created_new) = self.scaffold_new_project_if_missing(dir, &config_path, window, cx)
        else {
            return;
        };

        // Always drop the user into the GUI editor for a newly created project
        // without overriding their saved config editor mode preference.
        self.force_gui_config_paths
            .insert(canonical_config_key(&config_path));
        if let Err(err) = self.open_project_path(dir, window, cx) {
            warn!(error = %err, dir = %dir.display(), "failed to open new project");
            Self::open_error_dialog(
                t(keys::DIALOG_NEW_PROJECT_ERROR_TITLE),
                err.to_string(),
                window,
                cx,
            );
            cx.notify();
            return;
        }
        if self.model.active_file() != Some(&config_path) {
            self.load_file_into_editor(&config_path, window, cx);
            self.refresh_tree(cx);
        }
        if created_new {
            info!(dir = %dir.display(), "created new Polyglot project");
        }
        cx.notify();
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
                .child(render_new_file_form_body(
                    &name_input,
                    hint.clone(),
                    err_msg,
                    cx,
                ))
                .footer(render_new_file_form_footer(
                    |window, cx| {
                        window.close_dialog(cx);
                    },
                    move |window, cx| {
                        let raw = input_create.read(cx).value().to_string();
                        studio_create.update(cx, |s, cx| {
                            s.submit_new_locale_file(project_ix, &locale_create, &raw, window, cx);
                        });
                    },
                ))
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
                    self.model.select_project(project_ix);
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
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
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
                        .child(with_tooltip(
                            "rename-file-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("rename-file-cancel-btn")
                                .accessibility_id("dialog.rename-file.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "rename-file-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_RENAME_FILE_CONFIRM),
                            Button::new("rename-file-confirm-btn")
                                .accessibility_id("dialog.rename-file.confirm")
                                .small()
                                .primary()
                                .icon(IconName::Pencil)
                                .label(t(keys::DIALOG_RENAME_FILE_BTN))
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
                        )),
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
                        .child(with_tooltip(
                            "delete-file-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-file-cancel-btn")
                                .accessibility_id("dialog.delete-file.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-file-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_DELETE_FILE_CONFIRM),
                            Button::new("delete-file-confirm-btn")
                                .accessibility_id("dialog.delete-file.confirm")
                                .small()
                                .danger()
                                .icon(IconName::Trash)
                                .label(t(keys::DIALOG_DELETE_FILE_BTN))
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
                        )),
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
                        .child(with_tooltip(
                            "delete-locale-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("delete-locale-cancel-btn")
                                .accessibility_id("dialog.delete-locale.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "delete-locale-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_DELETE_LOCALE_CONFIRM),
                            Button::new("delete-locale-confirm-btn")
                                .accessibility_id("dialog.delete-locale.confirm")
                                .small()
                                .danger()
                                .icon(IconName::Trash)
                                .label(t(keys::DIALOG_DELETE_LOCALE_BTN))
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
                        )),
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
        let fallback = match self.model.delete_target_locale(project_ix, locale) {
            Ok(fallback) => fallback,
            Err(err) => {
                self.file_dialog_error = Some(err.to_string());
                cx.notify();
                return;
            }
        };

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
                        .child(with_tooltip(
                            "remove-target-cancel-tip",
                            t(keys::TOOLTIP_DIALOG_CANCEL),
                            Button::new("remove-target-cancel-btn")
                                .accessibility_id("dialog.remove-target.cancel")
                                .small()
                                .outline()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(|_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        ))
                        .child(with_tooltip(
                            "remove-target-confirm-tip",
                            t(keys::TOOLTIP_DIALOG_REMOVE_TARGET_CONFIRM),
                            Button::new("remove-target-confirm-btn")
                                .accessibility_id("dialog.remove-target.confirm")
                                .small()
                                .danger()
                                .icon(IconName::Trash)
                                .label(t(keys::DIALOG_REMOVE_TARGET_BTN))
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
                        )),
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

    fn open_project_info_dialog(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj) = self.model.projects.get(project_ix) else {
            return;
        };
        let info = build_project_info_snapshot(proj);

        window.open_dialog(cx, move |dialog, _window, cx| {
            let info = info.clone();
            dialog
                .title(t(keys::DIALOG_PROJECT_INFO_TITLE))
                .w(px(540.))
                .child(
                    v_flex()
                        .w_full()
                        .max_h(px(520.))
                        .overflow_y_scrollbar()
                        .child(
                            v_flex()
                                .w_full()
                                .min_w_0()
                                .pr_4()
                                .gap_3()
                                .child(render_project_info_section(&info, true, cx)),
                        ),
                )
                .footer(
                    h_flex().w_full().justify_end().child(with_tooltip(
                        "project-info-close-tip",
                        t(keys::TOOLTIP_DIALOG_CLOSE),
                        Button::new("project-info-close-btn")
                            .accessibility_id("dialog.project-info.close")
                            .accessibility_label(t(keys::DIALOG_CLOSE_BTN))
                            .small()
                            .primary()
                            .label(t(keys::DIALOG_CLOSE_BTN))
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )),
                )
        });
    }

    fn open_about_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app_icon = Arc::new(Image::from_bytes(ImageFormat::Png, APP_ICON_PNG.to_vec()));
        let version_label = tf(
            keys::DIALOG_ABOUT_VERSION,
            &[("version", env!("CARGO_PKG_VERSION").into())],
        );
        let build_label = if cfg!(debug_assertions) {
            t(keys::DIALOG_ABOUT_BUILD_DEBUG)
        } else {
            t(keys::DIALOG_ABOUT_BUILD_RELEASE)
        };

        window.open_dialog(cx, move |dialog, _window, cx| {
            let build_tag = Tag::secondary()
                .xsmall()
                .outline()
                .child(build_label.clone());

            let body = v_flex()
                .w_full()
                .items_center()
                .gap_3()
                .pt_2()
                .pb_4()
                .child(img(app_icon.clone()).w(px(72.)).h(px(72.)).rounded(px(16.)))
                .child(
                    div()
                        .text_lg()
                        .font_bold()
                        .text_color(cx.theme().foreground)
                        .child(t(keys::MENU_APP_NAME)),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(version_label.clone()),
                        )
                        .child(build_tag),
                )
                .child(
                    div()
                        .text_xs()
                        .text_center()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::DIALOG_ABOUT_TAGLINE)),
                );

            dialog.w(px(360.)).child(body)
        });
    }

    fn open_workspace_info_dialog(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(info) = build_workspace_info_snapshot(&self.model, workspace_ix) else {
            return;
        };

        window.open_dialog(cx, move |dialog, _window, cx| {
            let info = info.clone();
            let mut content = v_flex().w_full().min_w_0().pr_4().gap_3().child(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(info.name.clone()),
            );

            if info.projects.is_empty() {
                content = content.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::DIALOG_INFO_NO_PROJECTS)),
                );
            } else {
                for project in &info.projects {
                    content = content.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .pt_3()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(render_project_info_section(project, true, cx)),
                    );
                }
            }

            content = content.child(
                div()
                    .w_full()
                    .min_w_0()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(render_info_row(
                        t(keys::DIALOG_INFO_WORKSPACE_PATH),
                        info.path.clone(),
                        true,
                        cx,
                    )),
            );

            let body = v_flex()
                .w_full()
                .max_h(px(520.))
                .overflow_y_scrollbar()
                .child(content);

            dialog
                .title(t(keys::DIALOG_WORKSPACE_INFO_TITLE))
                .w(px(580.))
                .child(body)
                .footer(
                    h_flex().w_full().justify_end().child(with_tooltip(
                        "workspace-info-close-tip",
                        t(keys::TOOLTIP_DIALOG_CLOSE),
                        Button::new("workspace-info-close-btn")
                            .accessibility_id("dialog.workspace-info.close")
                            .accessibility_label(t(keys::DIALOG_CLOSE_BTN))
                            .small()
                            .primary()
                            .label(t(keys::DIALOG_CLOSE_BTN))
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )),
                )
        });
    }

    fn open_settings_dialog(
        &mut self,
        initial_tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_active_tab = initial_tab.min(2);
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

        let max_tool_rounds_str = self.settings.ai_max_tool_rounds.to_string();
        let max_tool_rounds_input =
            if let Some(existing) = self.settings_max_tool_rounds_input.clone() {
                existing.update(cx, |inp, cx| {
                    inp.set_value(max_tool_rounds_str.clone(), window, cx);
                });
                existing
            } else {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(max_tool_rounds_str.clone())
                        .placeholder(crate::ai::MAX_TOOL_ROUNDS.to_string())
                });
                self.settings_max_tool_rounds_input = Some(state.clone());
                state
            };
        self.settings_max_tool_rounds_sub = Some(cx.subscribe_in(
            &max_tool_rounds_input,
            window,
            |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    let raw = state.read(cx).value().trim().to_string();
                    if let Ok(parsed) = raw.parse::<usize>() {
                        this.set_ai_max_tool_rounds(parsed, cx);
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let normalized = this.settings.ai_max_tool_rounds.to_string();
                    if state.read(cx).value().as_ref() != normalized {
                        state.update(cx, |inp, cx| {
                            inp.set_value(normalized, window, cx);
                        });
                    }
                }
                _ => {}
            },
        ));

        self.settings_expanded_provider = None;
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
            let auto_translate_new_language = studio.read(cx).settings.auto_translate_new_language;
            let studio_for_tabs = studio.clone();

            let tab_body = if active_tab == 0 {
                Self::render_settings_general_tab(
                    &studio,
                    auto_translate_new_language,
                    &max_tool_rounds_input,
                    cx,
                )
            } else if active_tab == 1 {
                Self::render_settings_appearance_tab(&studio, current_pref, current_palette, cx)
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
                let mut visible_count = 0usize;
                let filtered_rows: Vec<_> = providers
                    .into_iter()
                    .enumerate()
                    .filter_map(|(ix, provider)| {
                        let row = Self::render_ai_provider_key_row(
                            &studio,
                            ix,
                            visible_count > 0,
                            &provider,
                            &search_query,
                            keystore_writable,
                            cx,
                        )?;
                        visible_count += 1;
                        Some(row)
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
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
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
                                v_flex().children(filtered_rows).into_any_element()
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
                                        .accessibility_id("settings.tab.general")
                                        .aria_label(t(keys::SETTINGS_TAB_GENERAL))
                                        .tooltip(text_tooltip(t(
                                            keys::TOOLTIP_SETTINGS_TAB_GENERAL,
                                        )))
                                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                        .label(t(keys::SETTINGS_TAB_GENERAL)),
                                )
                                .child(
                                    Tab::new()
                                        .accessibility_id("settings.tab.appearance")
                                        .aria_label(t(keys::SETTINGS_TAB_APPEARANCE))
                                        .tooltip(text_tooltip(t(
                                            keys::TOOLTIP_SETTINGS_TAB_APPEARANCE,
                                        )))
                                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                        .label(t(keys::SETTINGS_TAB_APPEARANCE)),
                                )
                                .child(
                                    Tab::new()
                                        .accessibility_id("settings.tab.ai-providers")
                                        .aria_label(t(keys::SETTINGS_TAB_AI_PROVIDERS))
                                        .tooltip(text_tooltip(t(keys::TOOLTIP_SETTINGS_TAB_AI)))
                                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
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

    fn apply_theme_preference(
        &mut self,
        chosen: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.theme = chosen;
        chosen.apply(self.settings.palette, Some(window), cx);
        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to save GUI settings");
        }
        cx.notify();
    }

    fn apply_theme_palette(
        &mut self,
        palette: ThemePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.palette = palette;
        self.settings.theme.apply(palette, Some(window), cx);
        if let Err(err) = self.settings.save() {
            warn!(error = %err, "failed to save GUI settings");
        }
        cx.notify();
    }

    fn save_ai_provider_key(
        &mut self,
        env_name: &str,
        raw: &str,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.ai_keystore.set_key(env_name, raw) {
            Ok(()) => {
                self.settings_key_error = None;
                input.update(cx, |inp, cx| {
                    inp.set_value("", window, cx);
                    inp.set_placeholder(t(keys::SETTINGS_AI_KEY_PLACEHOLDER_SAVED), window, cx);
                });
                self.refresh_ai_models(window, cx);
            }
            Err(err) => {
                self.settings_key_error = Some(err.to_string());
            }
        }
        cx.notify();
    }

    fn remove_ai_provider_key(
        &mut self,
        env_name: &str,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.ai_keystore.remove_key(env_name) {
            Ok(()) => {
                self.settings_key_error = None;
                let next_src = self.ai_keystore.key_source(env_name, process_env);
                let next_ph = match next_src {
                    KeySource::Env => t(keys::SETTINGS_AI_KEY_PLACEHOLDER_ENV),
                    _ => t(keys::SETTINGS_AI_KEY_PLACEHOLDER),
                };
                input.update(cx, |inp, cx| {
                    inp.set_placeholder(next_ph, window, cx);
                });
                self.refresh_ai_models(window, cx);
            }
            Err(err) => {
                self.settings_key_error = Some(err.to_string());
            }
        }
        cx.notify();
    }

    /// Enables or disables automatic AI translation when adding a new language.
    pub fn set_auto_translate_new_language(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.auto_translate_new_language == enabled {
            return;
        }
        self.settings.auto_translate_new_language = enabled;
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist auto-translate setting");
        }
        cx.notify();
    }

    /// Sets the maximum number of tool-calling rounds allowed per AI assistant turn.
    pub fn set_ai_max_tool_rounds(&mut self, rounds: usize, cx: &mut Context<Self>) {
        let clamped = crate::ai::clamp_tool_rounds(rounds);
        if self.settings.ai_max_tool_rounds == clamped {
            return;
        }
        self.settings.ai_max_tool_rounds = clamped;
        if !self.is_persist_disabled()
            && let Err(err) = self.settings.save()
        {
            warn!(error = %err, "failed to persist AI max tool rounds setting");
        }
        cx.notify();
    }

    fn render_settings_general_tab(
        studio: &Entity<Self>,
        auto_translate_new_language: bool,
        max_tool_rounds_input: &Entity<InputState>,
        cx: &App,
    ) -> AnyElement {
        let studio_for_switch = studio.clone();
        let switch_label = t(keys::SETTINGS_TRANSLATE_AUTO_NEW_LANG);
        let switch_tip = t(keys::TOOLTIP_SETTINGS_TRANSLATE_AUTO_NEW_LANG);
        let min_rounds = crate::ai::MIN_TOOL_ROUNDS as i64;
        let max_rounds = crate::ai::MAX_CONFIGURABLE_TOOL_ROUNDS as i64;
        let max_rounds_label = t(keys::SETTINGS_GENERAL_MAX_TOOL_ROUNDS);
        let max_rounds_desc = tf(
            keys::SETTINGS_GENERAL_MAX_TOOL_ROUNDS_DESC,
            &[("min", min_rounds.into()), ("max", max_rounds.into())],
        );
        let max_rounds_tip = tf(
            keys::TOOLTIP_SETTINGS_GENERAL_MAX_TOOL_ROUNDS,
            &[("min", min_rounds.into()), ("max", max_rounds.into())],
        );

        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(t(keys::SETTINGS_GENERAL_HEADING)),
            )
            .child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2p5()
                    .gap_4()
                    .items_center()
                    .justify_between()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.25))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(switch_label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t(keys::SETTINGS_TRANSLATE_AUTO_NEW_LANG_DESC)),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-general-auto-new-lang-wrap")
                            .flex_shrink_0()
                            .accessibility_id("settings.general.auto-new-language")
                            .tooltip(text_tooltip(switch_tip))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .child(
                                Switch::new("settings-general-auto-new-lang-switch")
                                    .accessibility_label(switch_label)
                                    .small()
                                    .checked(auto_translate_new_language)
                                    .on_click(move |checked, _, cx| {
                                        let enabled = *checked;
                                        studio_for_switch.update(cx, |studio, cx| {
                                            studio.set_auto_translate_new_language(enabled, cx);
                                        });
                                    }),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2p5()
                    .gap_4()
                    .items_center()
                    .justify_between()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.25))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(max_rounds_label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(max_rounds_desc),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-general-max-tool-rounds-wrap")
                            .w(px(88.))
                            .flex_shrink_0()
                            .tooltip(text_tooltip(max_rounds_tip))
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                            .child(
                                Input::new(max_tool_rounds_input)
                                    .accessibility_id("settings.general.max-tool-rounds")
                                    .aria_label(max_rounds_label)
                                    .small(),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_appearance_tab(
        studio: &Entity<Self>,
        current_pref: ThemePreference,
        current_palette: ThemePalette,
        cx: &App,
    ) -> AnyElement {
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
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .label(mode_label)
                            }))
                            .on_click(move |ix, window, cx| {
                                let chosen = ThemePreference::from_index(*ix);
                                studio_for_mode.update(cx, |studio, cx| {
                                    studio.apply_theme_preference(chosen, window, cx);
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
                                ThemePalette::ALL.iter().enumerate().map(|(ix, &palette)| {
                                    Self::render_palette_option_row(
                                        studio,
                                        ix,
                                        palette,
                                        current_palette,
                                        cx,
                                    )
                                }),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_palette_option_row(
        studio: &Entity<Self>,
        ix: usize,
        palette: ThemePalette,
        current_palette: ThemePalette,
        cx: &App,
    ) -> impl IntoElement {
        let is_selected = palette == current_palette;
        let (dark_bg, dark_acc, light_bg, light_acc) = palette.preview_swatches();
        let studio_for_palette = studio.clone();
        let palette_name = palette.display_name();
        let palette_tip = tf(
            keys::TOOLTIP_SETTINGS_PALETTE,
            &[("palette", palette_name.as_str().into())],
        );

        ListItem::new(("palette-opt", ix))
            .accessibility_id(format!("settings.appearance.palette.{}", palette.slug()))
            .accessibility_label(palette_name)
            .tooltip(text_tooltip(palette_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .h(px(32.))
            .px_2()
            .rounded(cx.theme().radius)
            .selected(is_selected)
            .on_click(move |_, window, cx| {
                studio_for_palette.update(cx, |studio, cx| {
                    studio.apply_theme_palette(palette, window, cx);
                });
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
                                    .when(is_selected, |d| d.font_semibold())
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
    }

    fn render_ai_provider_key_row(
        studio: &Entity<Self>,
        ix: usize,
        show_top_divider: bool,
        provider: &crate::ai::providers::ProviderInfo,
        search_query: &str,
        keystore_writable: bool,
        cx: &App,
    ) -> Option<AnyElement> {
        let env_name = provider.key_env?;
        if !search_query.is_empty()
            && !provider.label.to_lowercase().contains(search_query)
            && !provider.kind.as_str().to_lowercase().contains(search_query)
            && !env_name.to_lowercase().contains(search_query)
        {
            return None;
        }
        let input_entity = studio.read(cx).settings_key_inputs.get(env_name).cloned()?;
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
        let is_expanded = studio.read(cx).settings_expanded_provider == Some(env_name);
        let studio_toggle = studio.clone();
        let input_focus = input_entity.clone();
        let editor_row = is_expanded.then(|| {
            Self::render_ai_provider_key_editor(
                studio,
                ix,
                env_name,
                &provider.label,
                &input_entity,
                source,
                keystore_writable,
            )
        });

        Some(
            v_flex()
                .id(("ai-provider-key-row", ix))
                .when(show_top_divider, |row| {
                    row.border_t_1().border_color(cx.theme().border)
                })
                .child(
                    h_flex()
                        .id(("ai-provider-key-header", ix))
                        .accessibility_id(format!("settings.ai.provider.{ix}.toggle"))
                        .aria_label(provider.label.clone())
                        .px_3()
                        .py_2()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .cursor_pointer()
                        .hover(|s| s.bg(cx.theme().list_hover))
                        .on_click(move |_, window, cx| {
                            let expanded = studio_toggle.update(cx, |studio, cx| {
                                let next = if studio.settings_expanded_provider == Some(env_name) {
                                    None
                                } else {
                                    Some(env_name)
                                };
                                studio.settings_expanded_provider = next;
                                cx.notify();
                                next.is_some()
                            });
                            if expanded && keystore_writable {
                                input_focus.update(cx, |input, cx| {
                                    input.focus(window, cx);
                                });
                            }
                        })
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .child(provider.label.clone()),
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
                .when_some(editor_row, |row, editor| row.child(editor))
                .into_any_element(),
        )
    }

    fn render_ai_provider_key_editor(
        studio: &Entity<Self>,
        ix: usize,
        env_name: &'static str,
        provider_label: &str,
        input_entity: &Entity<InputState>,
        source: KeySource,
        keystore_writable: bool,
    ) -> AnyElement {
        let studio_save = studio.clone();
        let input_save = input_entity.clone();
        let studio_remove = studio.clone();
        let input_remove = input_entity.clone();
        let key_input_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_KEY_INPUT,
            &[
                ("provider", provider_label.into()),
                ("env", env_name.into()),
            ],
        );
        let key_save_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_KEY_SAVE,
            &[("provider", provider_label.into())],
        );
        let key_remove_tip = tf(
            keys::TOOLTIP_SETTINGS_AI_KEY_REMOVE,
            &[("provider", provider_label.into())],
        );

        h_flex()
            .px_3()
            .pb_2p5()
            .pt_0p5()
            .items_center()
            .gap_1p5()
            .child(
                div()
                    .id(("ai-provider-key-input-wrap", ix))
                    .flex_1()
                    .min_w_0()
                    .tooltip(text_tooltip(key_input_tip.clone()))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Input::new(input_entity)
                            .accessibility_id(format!("settings.ai.provider.{ix}.key-input"))
                            .aria_label(key_input_tip)
                            .small()
                            .disabled(!keystore_writable),
                    ),
            )
            .child(with_tooltip(
                ("save-key-tip", ix),
                key_save_tip,
                Button::new(("save-key-btn", ix))
                    .accessibility_id(format!("settings.ai.provider.{ix}.save"))
                    .small()
                    .primary()
                    .disabled(!keystore_writable)
                    .label(t(keys::SETTINGS_AI_KEY_SAVE))
                    .on_click(move |_, window, cx| {
                        let raw = input_save.read(cx).value().to_string();
                        if raw.trim().is_empty() {
                            return;
                        }
                        studio_save.update(cx, |studio, cx| {
                            studio.save_ai_provider_key(env_name, &raw, &input_save, window, cx);
                        });
                    }),
            ))
            .when(source == KeySource::Keyring, |row| {
                row.child(with_tooltip(
                    ("remove-key-tip", ix),
                    key_remove_tip,
                    Button::new(("remove-key-btn", ix))
                        .accessibility_id(format!("settings.ai.provider.{ix}.remove"))
                        .small()
                        .ghost()
                        .icon(IconName::Trash)
                        .label(t(keys::SETTINGS_AI_KEY_REMOVE))
                        .on_click(move |_, window, cx| {
                            studio_remove.update(cx, |studio, cx| {
                                studio.remove_ai_provider_key(env_name, &input_remove, window, cx);
                            });
                        }),
                ))
            })
            .into_any_element()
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
        if self.model.select_project(project_ix).is_none() {
            return false;
        }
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
                Some(ActiveDocument::Glossary { glossary_id }) => {
                    self.load_glossary_into_view(project_ix, &glossary_id, cx);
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
            TreeNodeKind::WorkspaceRoot { workspace_ix } => {
                let switched = self.model.active_workspace_summary_ix != Some(workspace_ix);
                self.model.set_active_workspace_summary(workspace_ix);
                self.sync_workspace_summary_view(workspace_ix, switched, window, cx);
            }
            TreeNodeKind::ProjectRoot { project_ix } => {
                self.model.clear_workspace_summary();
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
            TreeNodeKind::SourceFile {
                project_ix,
                locale: _,
                path,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                let span = SpanInfo {
                    file: Some(path),
                    line: None,
                    column: None,
                    byte_range: None,
                };
                self.jump_to_span(&span, window, cx);
            }
            TreeNodeKind::OutputFile {
                project_ix,
                target_ix,
                file_ix,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.open_output_in_editor(target_ix, file_ix, window, cx);
                self.persist_session(cx);
            }
            TreeNodeKind::GlossaryItem {
                project_ix,
                glossary_id,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.open_glossary_document(project_ix, &glossary_id, cx);
            }
            TreeNodeKind::WorkspaceGlossaryItem {
                workspace_ix,
                glossary_id,
            } => {
                self.open_workspace_glossary_document(workspace_ix, &glossary_id, cx);
            }
            TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix } => {
                self.open_workspace_overview(workspace_ix, window, cx);
            }
            TreeNodeKind::LocaleFolder { project_ix, .. }
            | TreeNodeKind::GlossariesRoot { project_ix }
            | TreeNodeKind::OutputRoot { project_ix }
            | TreeNodeKind::OutputGroup { project_ix, .. } => {
                if self.focus_project_from_tree(project_ix, true, window, cx) {
                    self.persist_session(cx);
                }
            }
        }
        self.sync_config_editor_readonly(cx);
        self.schedule_history_refresh(HistoryRefreshReason::Navigation, cx);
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
            TreeNodeKind::WorkspaceRoot { workspace_ix } => {
                if self
                    .model
                    .workspaces
                    .get(workspace_ix)
                    .is_some_and(|w| w.config_error.is_some())
                {
                    self.open_workspace_config_editor(
                        workspace_ix,
                        Some(ConfigEditorMode::Toml),
                        window,
                        cx,
                    );
                    self.last_observed_tree_selection = Some(node_id.to_string());
                    return false;
                }
                let already_expanded = self.is_tree_node_expanded(node_id, cx);
                let already_ws_summary =
                    self.model.active_workspace_summary_ix == Some(workspace_ix);
                self.editing_workspace_config = false;
                self.model.set_active_workspace_summary(workspace_ix);
                if !already_ws_summary {
                    self.sync_workspace_summary_view(workspace_ix, true, window, cx);
                    if already_expanded {
                        self.select_tree_node_without_rebuild(node_id, cx);
                        stop_propagation = true;
                    } else {
                        self.last_observed_tree_selection = Some(node_id.to_string());
                    }
                } else {
                    self.last_observed_tree_selection = Some(node_id.to_string());
                }
            }
            TreeNodeKind::ProjectRoot { project_ix } => {
                if self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.config_error.is_some())
                {
                    self.open_project_config_file(
                        project_ix,
                        Some(ConfigEditorMode::Toml),
                        window,
                        cx,
                    );
                    self.last_observed_tree_selection = Some(node_id.to_string());
                    self.persist_session(cx);
                    return false;
                }
                let already_expanded = self.is_tree_node_expanded(node_id, cx);
                let is_configured = self
                    .model
                    .projects
                    .get(project_ix)
                    .is_some_and(|p| p.is_configured);
                let was_workspace_summary = self.model.is_viewing_workspace_summary();
                self.model.clear_workspace_summary();
                let switched = self.model.active_project_ix != Some(project_ix);
                let already_summary =
                    !was_workspace_summary && !switched && self.model.is_viewing_project_summary();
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
            TreeNodeKind::SourceFile {
                project_ix,
                locale: _,
                path,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                let span = SpanInfo {
                    file: Some(path),
                    line: None,
                    column: None,
                    byte_range: None,
                };
                self.jump_to_span(&span, window, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
            }
            TreeNodeKind::OutputFile {
                project_ix,
                target_ix,
                file_ix,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.open_output_in_editor(target_ix, file_ix, window, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
                self.persist_session(cx);
            }
            TreeNodeKind::GlossaryItem {
                project_ix,
                glossary_id,
            } => {
                self.focus_project_from_tree(project_ix, false, window, cx);
                self.open_glossary_document(project_ix, &glossary_id, cx);
            }
            TreeNodeKind::WorkspaceGlossaryItem {
                workspace_ix,
                glossary_id,
            } => {
                self.open_workspace_glossary_document(workspace_ix, &glossary_id, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
            }
            TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix } => {
                self.open_workspace_overview(workspace_ix, window, cx);
                self.last_observed_tree_selection = Some(node_id.to_string());
            }
            TreeNodeKind::LocaleFolder { project_ix, .. }
            | TreeNodeKind::GlossariesRoot { project_ix }
            | TreeNodeKind::OutputRoot { project_ix }
            | TreeNodeKind::OutputGroup { project_ix, .. } => {
                if self.focus_project_from_tree(project_ix, true, window, cx) {
                    self.persist_session(cx);
                }
                self.last_observed_tree_selection = Some(node_id.to_string());
            }
        }
        self.sync_config_editor_readonly(cx);
        self.schedule_history_refresh(HistoryRefreshReason::Navigation, cx);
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
        self.model.clear_workspace_summary();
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
        self.ensure_editor_visible(cx);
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

    /// Shows or hides the left project tree sidebar and updates menu checkmarks and persisted layout.
    pub fn set_sidebar_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_sidebar = visible;
        self.sync_app_menus(cx);
        self.persist_session(cx);
        cx.notify();
    }

    /// Shows or hides the center editor pane and updates menu checkmarks and persisted layout.
    pub fn set_editor_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_editor = visible;
        self.sync_app_menus(cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn ensure_editor_visible(&mut self, cx: &mut Context<Self>) {
        if !self.show_editor {
            self.set_editor_visible(true, cx);
        }
    }

    fn hide_all_panels_for_launch(&mut self) {
        self.show_sidebar = false;
        self.show_editor = false;
        self.show_diagnostics = false;
        self.show_history = false;
        self.show_ai_chat = false;
    }

    fn restore_panels_if_all_hidden(&mut self) {
        if !self.all_panels_hidden() {
            return;
        }
        let layout = &self.settings.layout;
        self.show_sidebar = layout.show_sidebar;
        self.show_editor = layout.show_editor;
        self.show_diagnostics = layout.show_diagnostics;
        self.show_history = layout.show_history;
        self.show_ai_chat = layout.show_ai_chat;
        if self.all_panels_hidden() {
            self.show_sidebar = true;
            self.show_editor = true;
        }
    }

    /// Shows or hides the History & Time Travel right-hand sidebar and refreshes its scope.
    pub fn set_history_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_history = visible;
        if visible {
            let locked = self.is_active_project_ai_locked();
            self.history_panel
                .update(cx, |panel, cx| panel.set_readonly(locked, cx));
            self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
        } else {
            self.history_refresh_task = None;
            self.history_load_more_task = None;
        }
        self.sync_app_menus(cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn workspace_history_refresh_request(&self, ws_ix: usize) -> Option<HistoryRefreshRequest> {
        let ws = self.model.workspaces.get(ws_ix)?;
        let mut members = Vec::new();
        let mut available_locales: Vec<String> = Vec::new();
        for proj_ix in self.model.workspace_member_project_indices(ws_ix) {
            let Some(proj) = self.model.projects.get(proj_ix) else {
                continue;
            };
            if !proj.is_configured || proj.is_missing {
                continue;
            }
            members.push((proj.root_dir.clone(), proj.config.project.name.clone()));
            if !available_locales.contains(&proj.config.project.source_locale) {
                available_locales.push(proj.config.project.source_locale.clone());
            }
            for loc in &proj.config.project.locales {
                if !available_locales.contains(loc) {
                    available_locales.push(loc.clone());
                }
            }
        }
        let ws_key = HistoryLocaleKey::Workspace(ws.root_dir.clone());
        let locale = self
            .history_selected_locales
            .get(&ws_key)
            .filter(|loc| available_locales.contains(loc))
            .cloned()
            .or_else(|| available_locales.first().cloned())
            .unwrap_or_else(|| "en".to_string());
        Some(HistoryRefreshRequest::Workspace {
            workspace_root: ws.root_dir.clone(),
            workspace_name: ws.name.clone(),
            locale,
            available_locales,
            members,
        })
    }

    fn current_history_refresh_request(&self) -> HistoryRefreshRequest {
        if let Some(ws_ix) = self.model.active_workspace_summary_ix
            && let Some(req) = self.workspace_history_refresh_request(ws_ix)
        {
            return req;
        }

        let Some(proj) = self.model.active_project() else {
            return HistoryRefreshRequest::Empty;
        };
        if let Some(ActiveDocument::Glossary { glossary_id }) = &proj.active_doc {
            return HistoryRefreshRequest::Glossary {
                glossary_id: glossary_id.clone(),
            };
        }
        let proj_key = HistoryLocaleKey::Project(proj.root_dir.clone());
        let active_locale = self
            .history_selected_locales
            .get(&proj_key)
            .filter(|loc| proj.config.project.locales.contains(loc))
            .cloned()
            .unwrap_or_else(|| proj.config.project.source_locale.clone());
        HistoryRefreshRequest::Locale {
            project_root: proj.root_dir.clone(),
            project_name: proj.config.project.name.clone(),
            is_source: active_locale == proj.config.project.source_locale,
            locale: active_locale,
            available_locales: proj.config.project.locales.clone(),
        }
    }

    fn remember_history_locale_for_current_scope(&mut self, locale: String) {
        if let Some(ws_ix) = self.model.active_workspace_summary_ix
            && let Some(ws) = self.model.workspaces.get(ws_ix)
        {
            self.history_selected_locales
                .insert(HistoryLocaleKey::Workspace(ws.root_dir.clone()), locale);
            return;
        }
        if let Some(proj) = self.model.active_project() {
            self.history_selected_locales
                .insert(HistoryLocaleKey::Project(proj.root_dir.clone()), locale);
        }
    }

    fn invalidate_history_cache(&mut self) {
        self.history_page_cache.clear();
    }

    fn cache_history_page(&mut self, page: &HistoryPageResult, edited_only: bool) {
        let Some(scope) = page.snapshot.scope() else {
            return;
        };
        self.history_page_cache
            .retain(|c| !(c.scope == scope && c.edited_only == edited_only));
        self.history_page_cache.insert(
            0,
            CachedHistoryPage {
                scope,
                edited_only,
                page: page.clone(),
            },
        );
        if self.history_page_cache.len() > HISTORY_CACHE_CAPACITY {
            self.history_page_cache.truncate(HISTORY_CACHE_CAPACITY);
        }
    }

    fn lookup_cached_history_page(
        &mut self,
        scope: &crate::history_panel::HistoryScope,
        edited_only: bool,
    ) -> Option<HistoryPageResult> {
        let pos = self
            .history_page_cache
            .iter()
            .position(|c| &c.scope == scope && c.edited_only == edited_only)?;
        let entry = self.history_page_cache.remove(pos);
        let page = entry.page.clone();
        self.history_page_cache.insert(0, entry);
        Some(page)
    }

    fn apply_history_page(
        &mut self,
        page: HistoryPageResult,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        self.history_cursor = page.next_cursor;
        let has_more = page.has_more;
        match page.snapshot {
            HistorySnapshot::Empty => {
                self.history_panel.update(cx, |p, cx| p.set_empty(cx));
            }
            HistorySnapshot::Glossary {
                glossary_id,
                glossary_name,
                items,
            } => {
                self.history_panel.update(cx, |p, cx| {
                    if append {
                        p.append_glossary_history_page(items, has_more, cx);
                    } else {
                        p.set_glossary_history_page(
                            glossary_id,
                            glossary_name,
                            items,
                            has_more,
                            cx,
                        );
                    }
                });
            }
            HistorySnapshot::Workspace {
                workspace_root,
                workspace_name,
                locale,
                available_locales,
                items,
            } => {
                self.history_panel.update(cx, |p, cx| {
                    if append {
                        p.append_workspace_history_page(items, has_more, cx);
                    } else {
                        p.set_workspace_history_page(
                            workspace_root,
                            workspace_name,
                            locale,
                            available_locales,
                            items,
                            has_more,
                            cx,
                        );
                    }
                });
            }
            HistorySnapshot::Locale {
                project_root,
                project_name,
                locale,
                available_locales,
                is_source,
                items,
            } => {
                self.history_panel.update(cx, |p, cx| {
                    if append {
                        p.append_locale_history_page(items, has_more, cx);
                    } else {
                        p.set_locale_history_page(
                            project_root,
                            project_name,
                            locale,
                            available_locales,
                            is_source,
                            items,
                            has_more,
                            cx,
                        );
                    }
                });
            }
        }
    }

    /// Reloads page 1 of the History & Time Travel sidebar synchronously for the focused scope.
    pub fn refresh_history_panel(&mut self, cx: &mut Context<Self>) {
        self.history_refresh_task = None;
        self.history_load_more_task = None;
        self.history_request_gen = self.history_request_gen.wrapping_add(1);
        let req = self.current_history_refresh_request();
        let edited_only = self.history_edited_only;
        let page = load_history_page(
            self.db_path.as_deref(),
            req,
            None,
            HISTORY_PAGE_SIZE,
            edited_only,
        );
        self.cache_history_page(&page, edited_only);
        self.apply_history_page(page, false, cx);
    }

    /// Schedules an asynchronous off-UI-thread page-1 refresh of the History sidebar when visible.
    ///
    /// - `Navigation`: only reloads when the active workspace, project or glossary scope actually
    ///   changes (opening source/output files within the same project is a zero-cost no-op).
    /// - `ExplicitControl`: reloads immediately (or hits the cache) on panel open, locale switch or
    ///   `Edited` filter toggle.
    /// - `DataChanged`: refreshes silently in the background without flashing the preloader.
    fn schedule_history_refresh(&mut self, reason: HistoryRefreshReason, cx: &mut Context<Self>) {
        if !self.show_history || self.database_missing {
            self.history_refresh_task = None;
            self.history_load_more_task = None;
            return;
        }
        let req = self.current_history_refresh_request();
        if matches!(req, HistoryRefreshRequest::Empty) {
            self.history_refresh_task = None;
            self.history_load_more_task = None;
            self.history_cursor = None;
            self.history_panel.update(cx, |p, cx| p.set_empty(cx));
            return;
        }
        let edited_only = self.history_edited_only;
        let target_scope = req.target_scope();
        let scope_changed = target_scope
            .as_ref()
            .is_some_and(|s| s != self.history_panel.read(cx).scope());

        // Navigation within the same workspace/project/glossary (e.g. opening a source file)
        // must not reload the History view.
        if reason == HistoryRefreshReason::Navigation && !scope_changed {
            return;
        }

        let use_cache = reason != HistoryRefreshReason::DataChanged;
        if use_cache
            && let Some(scope) = target_scope.as_ref()
            && let Some(cached) = self.lookup_cached_history_page(scope, edited_only)
        {
            self.history_refresh_task = None;
            self.history_load_more_task = None;
            self.history_request_gen = self.history_request_gen.wrapping_add(1);
            self.apply_history_page(cached, false, cx);
            return;
        }

        self.history_request_gen = self.history_request_gen.wrapping_add(1);
        let req_gen = self.history_request_gen;
        self.history_load_more_task = None;
        if reason != HistoryRefreshReason::DataChanged
            && let Some(scope) = target_scope
        {
            self.history_cursor = None;
            self.history_panel
                .update(cx, |p, cx| p.begin_loading_scope(scope, cx));
        }

        let debounce = reason == HistoryRefreshReason::Navigation;
        let db_path = self.db_path.clone();
        self.history_refresh_task = Some(cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor()
                    .timer(Duration::from_millis(HISTORY_SWITCH_DEBOUNCE_MS))
                    .await;
            }
            let page = cx
                .background_spawn(async move {
                    load_history_page(
                        db_path.as_deref(),
                        req,
                        None,
                        HISTORY_PAGE_SIZE,
                        edited_only,
                    )
                })
                .await;
            let _ = this.update(cx, |studio, cx| {
                if studio.history_request_gen != req_gen {
                    return;
                }
                studio.history_refresh_task = None;
                if studio.show_history && !studio.database_missing {
                    studio.cache_history_page(&page, edited_only);
                    studio.apply_history_page(page, false, cx);
                }
            });
        }));
    }

    fn spawn_history_load_more(&mut self, cx: &mut Context<Self>) {
        if !self.show_history || self.database_missing {
            self.history_panel
                .update(cx, |p, cx| p.set_loading_more(false, cx));
            return;
        }
        let Some(cursor) = self.history_cursor.clone() else {
            self.history_panel
                .update(cx, |p, cx| p.set_loading_more(false, cx));
            return;
        };
        let req = self.current_history_refresh_request();
        if matches!(req, HistoryRefreshRequest::Empty) {
            self.history_panel
                .update(cx, |p, cx| p.set_loading_more(false, cx));
            return;
        }
        let req_gen = self.history_request_gen;
        let edited_only = self.history_edited_only;
        let db_path = self.db_path.clone();
        self.history_load_more_task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    load_history_page(
                        db_path.as_deref(),
                        req,
                        Some(cursor),
                        HISTORY_PAGE_SIZE,
                        edited_only,
                    )
                })
                .await;
            let _ = this.update(cx, |studio, cx| {
                if studio.history_request_gen != req_gen {
                    return;
                }
                studio.history_load_more_task = None;
                if studio.show_history && !studio.database_missing {
                    studio.apply_history_page(page, true, cx);
                }
            });
        }));
    }

    fn on_history_panel_event(
        &mut self,
        _panel: &Entity<HistoryPanelView>,
        event: &HistoryPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            HistoryPanelEvent::Close => self.set_history_visible(false, cx),
            HistoryPanelEvent::SelectLocale(loc) => {
                self.remember_history_locale_for_current_scope(loc.clone());
                self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
            }
            HistoryPanelEvent::LoadMore => {
                self.spawn_history_load_more(cx);
            }
            HistoryPanelEvent::SetEditedOnly(edited_only) => {
                self.history_edited_only = *edited_only;
                self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
            }
            HistoryPanelEvent::OpenFile {
                project_root,
                rel_path,
                ..
            } => {
                self.open_history_source_file(project_root.as_deref(), rel_path, window, cx);
            }
            HistoryPanelEvent::RevertLocaleItem {
                project_root,
                locale,
                entry_key,
                attribute_name,
                kind,
                change_hash_hex,
                restore_deleted_previous,
            } => {
                self.spawn_locale_history_revert(
                    project_root.clone(),
                    locale.clone(),
                    entry_key.clone(),
                    attribute_name.clone(),
                    *kind,
                    change_hash_hex.clone(),
                    *restore_deleted_previous,
                    window,
                    cx,
                );
            }
            HistoryPanelEvent::RevertGlossaryItem {
                glossary_id,
                term_id,
                term_label,
                change_hash_hex,
                restore_deleted_previous,
            } => {
                self.spawn_glossary_history_revert(
                    glossary_id.clone(),
                    term_id.clone(),
                    term_label.clone(),
                    change_hash_hex.clone(),
                    *restore_deleted_previous,
                    window,
                    cx,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_locale_history_revert(
        &mut self,
        project_root: Option<PathBuf>,
        locale: String,
        entry_key: String,
        attribute_name: Option<String>,
        kind: polyglot_lib::HistoryItemKind,
        change_hash_hex: String,
        restore_deleted_previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_active_project_ai_locked() {
            return;
        }
        let proj_ix = project_root
            .as_deref()
            .and_then(|root| self.model.projects.iter().position(|p| p.root_dir == root))
            .or(self.model.active_project_ix);
        let Some(proj_ix) = proj_ix else {
            return;
        };
        let Some(proj) = self.model.projects.get(proj_ix) else {
            return;
        };
        let root = proj.root_dir.clone();
        let cfg = proj.config.clone();
        let db_path = self.db_path.clone();
        let refresh_req = self.current_history_refresh_request();
        let edited_only = self.history_edited_only;
        self.invalidate_history_cache();
        self.history_request_gen = self.history_request_gen.wrapping_add(1);
        let req_gen = self.history_request_gen;
        self.history_panel.update(cx, |p, cx| p.set_busy(true, cx));

        self.history_revert_task = Some(cx.spawn_in(window, async move |this, cx| {
            let key_for_bg = entry_key.clone();
            let outcome = cx
                .background_spawn(async move {
                    let mut store = open_store_for_path(db_path.as_deref())?;
                    let rev = store.revert_locale_history_item(
                        &root,
                        &cfg,
                        &locale,
                        &key_for_bg,
                        attribute_name.as_deref(),
                        kind,
                        &change_hash_hex,
                        restore_deleted_previous,
                    )?;
                    let page = load_history_page_from_store(
                        &store,
                        refresh_req,
                        None,
                        HISTORY_PAGE_SIZE,
                        edited_only,
                    );
                    Ok::<_, polyglot_lib::PolyglotError>((rev, page))
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.history_revert_task = None;
                studio
                    .history_panel
                    .update(cx, |p, cx| p.set_busy(false, cx));
                studio.finish_locale_history_revert(
                    proj_ix,
                    &entry_key,
                    req_gen,
                    edited_only,
                    outcome,
                    window,
                    cx,
                );
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_locale_history_revert(
        &mut self,
        proj_ix: usize,
        entry_key: &str,
        req_gen: u64,
        edited_only: bool,
        outcome: std::result::Result<
            (polyglot_lib::RevertResult, HistoryPageResult),
            polyglot_lib::PolyglotError,
        >,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok((rev, page)) => {
                self.reload_active_source_if_materialized(
                    proj_ix,
                    &rev.materialized_paths,
                    window,
                    cx,
                );
                self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
                if self.show_history && self.history_request_gen == req_gen {
                    self.cache_history_page(&page, edited_only);
                    self.apply_history_page(page, false, cx);
                }
                let msg = tf(
                    keys::HISTORY_NOTIFICATION_REVERTED,
                    &[("key", entry_key.to_string().into())],
                );
                window.push_notification(Notification::success(msg), cx);
            }
            Err(err) => {
                let msg = tf(
                    keys::HISTORY_NOTIFICATION_REVERT_FAILED,
                    &[
                        ("key", entry_key.to_string().into()),
                        ("error", err.to_string().into()),
                    ],
                );
                window.push_notification(Notification::error(msg), cx);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_glossary_history_revert(
        &mut self,
        glossary_id: String,
        term_id: String,
        term_label: String,
        change_hash_hex: String,
        restore_deleted_previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_active_project_ai_locked() {
            return;
        }
        let db_path = self.db_path.clone();
        let refresh_req = self.current_history_refresh_request();
        let edited_only = self.history_edited_only;
        self.invalidate_history_cache();
        self.history_request_gen = self.history_request_gen.wrapping_add(1);
        let req_gen = self.history_request_gen;
        self.history_panel.update(cx, |p, cx| p.set_busy(true, cx));

        self.history_revert_task = Some(cx.spawn_in(window, async move |this, cx| {
            let gid_for_bg = glossary_id.clone();
            let outcome = cx
                .background_spawn(async move {
                    let mut store = open_store_for_path(db_path.as_deref())?;
                    store.revert_glossary_history_item(
                        &gid_for_bg,
                        &term_id,
                        &change_hash_hex,
                        restore_deleted_previous,
                    )?;
                    let page = load_history_page_from_store(
                        &store,
                        refresh_req,
                        None,
                        HISTORY_PAGE_SIZE,
                        edited_only,
                    );
                    Ok::<_, polyglot_lib::PolyglotError>(page)
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.history_revert_task = None;
                studio
                    .history_panel
                    .update(cx, |p, cx| p.set_busy(false, cx));
                studio.finish_glossary_history_revert(
                    &glossary_id,
                    &term_label,
                    req_gen,
                    edited_only,
                    outcome,
                    window,
                    cx,
                );
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_glossary_history_revert(
        &mut self,
        glossary_id: &str,
        term_label: &str,
        req_gen: u64,
        edited_only: bool,
        outcome: std::result::Result<HistoryPageResult, polyglot_lib::PolyglotError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(page) => {
                if let Some(proj_ix) = self.model.active_project_ix {
                    self.open_glossary_document(proj_ix, glossary_id, cx);
                }
                if self.show_history && self.history_request_gen == req_gen {
                    self.cache_history_page(&page, edited_only);
                    self.apply_history_page(page, false, cx);
                }
                let msg = tf(
                    keys::HISTORY_NOTIFICATION_REVERTED,
                    &[("key", term_label.to_string().into())],
                );
                window.push_notification(Notification::success(msg), cx);
            }
            Err(err) => {
                let msg = tf(
                    keys::HISTORY_NOTIFICATION_REVERT_FAILED,
                    &[
                        ("key", term_label.to_string().into()),
                        ("error", err.to_string().into()),
                    ],
                );
                window.push_notification(Notification::error(msg), cx);
            }
        }
    }

    fn open_history_source_file(
        &mut self,
        project_root: Option<&Path>,
        rel_path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let proj_ix = project_root
            .and_then(|root| self.model.projects.iter().position(|p| p.root_dir == root))
            .or(self.model.active_project_ix);
        let Some(proj_ix) = proj_ix else {
            return;
        };
        let Some(proj) = self.model.projects.get(proj_ix) else {
            return;
        };
        let locale = match self.history_panel.read(cx).scope() {
            crate::history_panel::HistoryScope::Locale { locale, .. }
            | crate::history_panel::HistoryScope::Workspace { locale, .. } => Some(locale.clone()),
            _ => None,
        };
        let base_dir = proj.root_dir.join(&proj.config.project.source_dir);
        let full_path = locale
            .as_deref()
            .map(|loc| base_dir.join(loc).join(rel_path))
            .filter(|p| p.exists())
            .unwrap_or_else(|| base_dir.join(rel_path));
        if full_path.exists() {
            if project_root.is_some() {
                self.focus_project_from_tree(proj_ix, false, window, cx);
                self.model.clear_workspace_summary();
            }
            let span = SpanInfo {
                file: Some(full_path),
                line: None,
                column: None,
                byte_range: None,
            };
            self.jump_to_span(&span, window, cx);
        }
    }

    fn reload_active_source_if_materialized(
        &mut self,
        proj_ix: usize,
        materialized_paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ActiveDocument::Source { path, .. }) = self
            .model
            .projects
            .get(proj_ix)
            .and_then(|p| p.active_doc.as_ref())
        else {
            return;
        };
        if !materialized_paths.iter().any(|p| p == path) {
            return;
        }
        if let Ok(text) = std::fs::read_to_string(path) {
            self.source_editor.update(cx, |ed, cx| {
                ed.set_value(text, window, cx);
            });
        }
    }

    /// Shows or hides the AI assistant chat panel and updates menu checkmarks and persisted layout.
    pub fn set_ai_chat_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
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
                if self.ai_session.draft_input != next_draft {
                    self.ai_session.draft_input = next_draft;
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
        if !self.has_active_ai_scope() || self.ai_session.streaming || !self.ai_has_models {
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
        self.ai_session.draft_input.clear();
        self.persist_session(cx);
        self.start_ai_turn(prompt, window, cx);
    }

    fn build_project_context_for(
        &self,
        project_ix: usize,
    ) -> Option<(ProjectContext, ProjectHandle)> {
        let proj = self.model.projects.get(project_ix)?;
        if !proj.is_configured {
            return None;
        }
        let is_active = self.model.active_project_ix == Some(project_ix);
        let active_file = if is_active {
            self.model
                .active_file()
                .and_then(|p| p.strip_prefix(&proj.root_dir).ok())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        } else {
            None
        };
        let active_locale = if is_active {
            self.model.active_file_locale().map(str::to_owned)
        } else {
            None
        };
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
            glossary_summary: TranslationStore::open_default()
                .ok()
                .and_then(|store| {
                    let db_proj = store.get_project_by_root(&proj.root_dir).ok()??;
                    store.build_glossary_prompt_summary(db_proj.id, 100).ok()
                })
                .unwrap_or_default(),
        };
        let handle = ProjectHandle::new(
            proj.root_dir.clone(),
            proj.config_path.clone(),
            proj.config.project.source_format,
        );
        Some((ctx, handle))
    }

    fn build_workspace_ai_scope(
        &self,
        workspace_ix: usize,
        only_project_indices: Option<&[usize]>,
    ) -> (Option<AiPromptContext>, Option<ToolTarget>, Vec<PathBuf>) {
        let Some(ws) = self.model.workspaces.get(workspace_ix) else {
            return (None, None, Vec::new());
        };
        let member_indices: Vec<usize> = match only_project_indices {
            Some(list) => list.to_vec(),
            None => self.model.workspace_member_project_indices(workspace_ix),
        };
        let mut contexts = Vec::new();
        let mut handles = Vec::new();
        let mut compile_keys = Vec::new();
        for proj_ix in member_indices {
            if let Some((ctx, handle)) = self.build_project_context_for(proj_ix) {
                compile_keys.push(canonical_config_key(&handle.config_path));
                handles.push(NamedProjectHandle {
                    name: ctx.project_name.clone(),
                    handle,
                });
                contexts.push(ctx);
            }
        }
        if handles.is_empty() {
            return (None, None, Vec::new());
        }
        let ws_ctx = WorkspacePromptContext {
            workspace_name: ws.name.clone(),
            projects: contexts,
        };
        let target = ToolTarget::Workspace { projects: handles };
        (
            Some(AiPromptContext::Workspace(ws_ctx)),
            Some(target),
            compile_keys,
        )
    }

    fn build_active_ai_scope(&self) -> (Option<AiPromptContext>, Option<ToolTarget>, Vec<PathBuf>) {
        if let Some(ws_ix) = self.model.active_workspace_summary_ix {
            return self.build_workspace_ai_scope(ws_ix, None);
        }
        let Some(proj_ix) = self.model.active_project_ix else {
            return (None, None, Vec::new());
        };
        match self.build_project_context_for(proj_ix) {
            Some((ctx, handle)) => {
                let key = canonical_config_key(&handle.config_path);
                (
                    Some(AiPromptContext::Project(ctx)),
                    Some(ToolTarget::Project(handle)),
                    vec![key],
                )
            }
            None => (None, None, Vec::new()),
        }
    }

    fn trigger_auto_translate_for_project(
        &mut self,
        project_ix: usize,
        target_locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.auto_translate_new_language {
            return;
        }
        let Some((project_name, source_locale, session_key)) = self
            .model
            .projects
            .get(project_ix)
            .filter(|p| p.is_configured)
            .map(|p| {
                (
                    p.config.project.name.clone(),
                    p.config.project.source_locale.clone(),
                    canonical_config_key(&p.config_path),
                )
            })
        else {
            return;
        };

        if !self.show_ai_chat {
            self.set_ai_chat_visible(true, cx);
        }
        if self.model.active_workspace_summary_ix.is_some()
            || self.model.active_project_ix != Some(project_ix)
        {
            self.focus_project_from_tree(project_ix, false, window, cx);
        }
        if self.selected_model.is_none() {
            return;
        }

        let Some((ctx, handle)) = self.build_project_context_for(project_ix) else {
            return;
        };
        let prompt =
            build_auto_translate_project_prompt(&project_name, &source_locale, target_locale);
        self.start_ai_turn_with_scope(
            prompt,
            Some(AiPromptContext::Project(ctx)),
            Some(ToolTarget::Project(handle)),
            vec![session_key],
            window,
            cx,
        );
    }

    fn trigger_auto_translate_for_workspace(
        &mut self,
        workspace_ix: usize,
        target_locale: &str,
        added_projects: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.auto_translate_new_language || added_projects.is_empty() {
            return;
        }
        let Some(ws_name) = self
            .model
            .workspaces
            .get(workspace_ix)
            .map(|w| w.name.clone())
        else {
            return;
        };

        if !self.show_ai_chat {
            self.set_ai_chat_visible(true, cx);
        }
        if self.model.active_workspace_summary_ix != Some(workspace_ix) {
            self.open_workspace_overview(workspace_ix, window, cx);
        }
        if self.selected_model.is_none() {
            return;
        }

        let project_pairs: Vec<(String, String)> = added_projects
            .iter()
            .filter_map(|&ix| self.model.projects.get(ix))
            .filter(|p| p.is_configured)
            .map(|p| {
                (
                    p.config.project.name.clone(),
                    p.config.project.source_locale.clone(),
                )
            })
            .collect();
        if project_pairs.is_empty() {
            return;
        }

        let (prompt_ctx, tool_target, compile_keys) =
            self.build_workspace_ai_scope(workspace_ix, Some(added_projects));
        let prompt = build_auto_translate_workspace_prompt(&ws_name, target_locale, &project_pairs);
        self.start_ai_turn_with_scope(prompt, prompt_ctx, tool_target, compile_keys, window, cx);
    }

    fn start_ai_turn(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_active_ai_scope() {
            return;
        }
        let (prompt_ctx, tool_target, compile_keys) = self.build_active_ai_scope();
        self.start_ai_turn_with_scope(prompt, prompt_ctx, tool_target, compile_keys, window, cx);
    }

    fn start_ai_turn_with_scope(
        &mut self,
        prompt: String,
        prompt_ctx: Option<AiPromptContext>,
        tool_target: Option<ToolTarget>,
        compile_keys: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if compile_keys.is_empty() || self.ai_session.streaming {
            return;
        }
        let Some(model_spec) = self.selected_model.clone() else {
            return;
        };

        let lock_guard = match crate::try_acquire_project_locks(self.window_id, &compile_keys) {
            Ok(guard) => guard,
            Err(_) => {
                self.ai_session.entries.push(ChatEntry::Notice {
                    is_error: true,
                    content: t(keys::AI_CHAT_PROJECT_LOCKED_OTHER_WINDOW),
                });
                cx.notify();
                return;
            }
        };

        // Cancel any pending auto-compile for the targeted project(s) so build outputs never race.
        for key in &compile_keys {
            self.compile_tasks.remove(key);
        }

        let system = system_prompt_for_scope(prompt_ctx.as_ref());
        let provider_label = SharedString::from(
            provider_label_from_spec(&model_spec).unwrap_or_else(|| model_spec.clone()),
        );

        let history_snapshot = {
            let session = &mut self.ai_session;
            session.entries.push(ChatEntry::User {
                content: prompt.clone(),
            });
            session.history.push(genai::chat::ChatMessage::user(prompt));
            session.streaming = true;
            session.dirty_uncompiled = false;
            session.active_target_keys = compile_keys;
            session.lock_guard = Some(lock_guard);
            session.current_turn_usage = TokenUsage::default();
            session.current_turn_started_at = Some(Instant::now());
            session.history.clone()
        };

        let (tx, mut rx) = mpsc::unbounded_channel::<TurnChannelMsg>();
        self.sync_ai_chat_list_and_scroll_to_end();
        let client = self.ai_client.clone();
        let model_for_task = model_spec.clone();
        let max_tool_rounds = self.settings.ai_max_tool_rounds;
        let tokio_handle = self.tokio_rt.spawn(async move {
            let mut history = history_snapshot;
            let tx_events = tx.clone();
            run_turn_for_target(
                &client,
                &model_for_task,
                system,
                &mut history,
                tool_target,
                max_tool_rounds,
                move |event| {
                    let _ = tx_events.send(TurnChannelMsg::Event(event));
                },
            )
            .await;
            let _ = tx.send(TurnChannelMsg::History(history));
        });
        let abort_guard = AbortOnDrop(tokio_handle.abort_handle());

        let ui_task = cx.spawn_in(window, async move |this, cx| {
            let _abort_guard = abort_guard;
            while let Some(msg) = rx.recv().await {
                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.handle_ai_turn_msg(&provider_label, msg, window, cx);
                });
            }
            let _ = this.update_in(cx, |studio, window, cx| {
                studio.finish_ai_session(false, window, cx);
            });
        });

        self.ai_session.task = Some(ui_task);
        self.ai_session.timer_task = Some(Self::spawn_ai_duration_timer(window, cx));
        self.sync_config_editor_readonly(cx);
        cx.notify();
    }

    fn spawn_ai_duration_timer(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep_going = this
                    .update(cx, |studio, cx| studio.tick_ai_duration(cx))
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
    }

    fn tick_ai_duration(&self, cx: &mut Context<Self>) -> bool {
        if self.ai_session.streaming {
            cx.notify();
            true
        } else {
            false
        }
    }

    fn handle_ai_turn_msg(
        &mut self,
        provider_label: &SharedString,
        msg: TurnChannelMsg,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut pending_effect: Option<ToolUiEffect> = None;

        {
            let session = &mut self.ai_session;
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
                            usage: None,
                            duration: None,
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
                            usage: None,
                            duration: None,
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
                    record_tool_finished(session, call_id, name, summary, ok, detail, &ui_effect);
                    pending_effect = ui_effect;
                }
                TurnChannelMsg::Event(AgentEvent::UsageReported(delta)) => {
                    session.session_usage.add_assign(delta);
                    session.current_turn_usage.add_assign(delta);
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

        // Apply deterministic project synchronization for the affected project (works for both
        // single-project turns and multi-project workspace turns).
        if let Some(effect) = pending_effect {
            let effect_key = canonical_config_key(effect.config_path());
            if let Some(proj_ix) = self.project_index_by_key(&effect_key) {
                self.apply_tool_ui_effect(proj_ix, effect, window, cx);
            }
        }

        self.sync_ai_chat_list_and_scroll_to_end();
        cx.notify();
    }

    fn sync_ai_chat_list_and_scroll_to_end(&self) {
        let count = self.ai_session.entries.len();
        let current = self.ai_chat_list_state.item_count();
        if current != count {
            self.ai_chat_list_state.splice(0..current, count);
        } else if count > 0 {
            self.ai_chat_list_state.remeasure_items((count - 1)..count);
        }
        self.ai_chat_list_state.scroll_to_end();
    }

    fn apply_tool_ui_effect(
        &mut self,
        proj_ix: usize,
        effect: ToolUiEffect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match effect {
            ToolUiEffect::ProjectFilesChanged { modified_path, .. } => {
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
            ToolUiEffect::CompileFinished { config, report, .. } => {
                self.model.apply_compile_result(proj_ix, *config, *report);
                self.refresh_tree(cx);
                if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                    if self
                        .model
                        .workspace_member_project_indices(ws_ix)
                        .contains(&proj_ix)
                    {
                        self.sync_workspace_summary_view(ws_ix, false, window, cx);
                    }
                } else if self.model.active_project_ix == Some(proj_ix) {
                    self.sync_project_summary_view(false, window, cx);
                    if self.model.is_viewing_output() {
                        self.sync_active_output_editor(window, cx);
                    }
                }
            }
        }
    }

    fn stop_active_ai_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_ai_session(true, window, cx);
    }

    fn finish_ai_session(
        &mut self,
        stopped_by_user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (needs_reconcile_compile, target_keys) = {
            let session = &mut self.ai_session;
            if !session.streaming && session.task.is_none() {
                return;
            }
            session.finish_open_assistant_stream(stopped_by_user);
            let turn_elapsed = session
                .current_turn_started_at
                .take()
                .map(|started| started.elapsed());
            if let Some(elapsed) = turn_elapsed {
                session.session_duration = session.session_duration.saturating_add(elapsed);
            }
            let turn_usage =
                (!session.current_turn_usage.is_empty()).then_some(session.current_turn_usage);
            if (turn_usage.is_some() || turn_elapsed.is_some())
                && let Some(ChatEntry::Assistant {
                    usage, duration, ..
                }) = session
                    .entries
                    .iter_mut()
                    .rev()
                    .find(|e| matches!(e, ChatEntry::Assistant { .. }))
            {
                *usage = turn_usage;
                *duration = turn_elapsed;
            }
            session.current_turn_usage = TokenUsage::default();
            if stopped_by_user {
                mark_running_tools_aborted(session);
            }
            session.streaming = false;
            session.task = None;
            session.timer_task = None;
            session.lock_guard = None;
            session.watch_mute_until =
                Some(Instant::now() + Duration::from_millis(AI_WATCH_GRACE_MS));
            let dirty = session.dirty_uncompiled;
            session.dirty_uncompiled = false;
            (dirty, session.active_target_keys.clone())
        };

        // Rebuild watchers so newly created locale directories are watched once unlocked.
        self.rebuild_watchers(window, cx);
        self.sync_config_editor_readonly(cx);

        // If files were modified without a subsequent compile_project (e.g. user clicked Stop),
        // schedule one clean compile for the affected project(s) to reconcile diagnostics and outputs.
        if needs_reconcile_compile {
            for key in &target_keys {
                if let Some(proj_ix) = self.project_index_by_key(key)
                    && self
                        .model
                        .projects
                        .get(proj_ix)
                        .is_some_and(|p| p.is_configured)
                {
                    self.schedule_compile(proj_ix, Duration::ZERO, window, cx);
                }
            }
        }

        cx.notify();
    }

    fn clear_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_session.streaming {
            self.finish_ai_session(true, window, cx);
        }
        self.ai_session.entries = vec![ChatEntry::Welcome];
        self.ai_session.history.clear();
        self.ai_session.session_usage = TokenUsage::default();
        self.ai_session.session_duration = Duration::ZERO;
        self.ai_session.current_turn_usage = TokenUsage::default();
        self.ai_session.current_turn_started_at = None;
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
        with_tooltip(
            SharedString::from(format!("panel-close-tip-{id}")),
            tooltip_text.clone(),
            Button::new(id)
                .accessibility_id(accessibility_id)
                .accessibility_label(tooltip_text)
                .xsmall()
                .ghost()
                .icon(IconName::X)
                .on_click(cx.listener(move |this, _, _, cx| on_close(this, cx))),
        )
    }

    fn active_tab_is_in_sandbox(&self) -> bool {
        if let Some(ws_ix) = self.model.active_workspace_summary_ix
            && let Some(ws) = self.model.workspaces.get(ws_ix)
        {
            return is_in_sandbox(&ws.root_dir);
        }
        self.model
            .active_project()
            .is_some_and(|proj| is_in_sandbox(&proj.root_dir))
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (status_icon, status_tag) = self.build_status_badge(cx);
        let compile_status = self.model.status();
        let has_diagnostics = matches!(
            compile_status,
            CompileStatus::Warnings(_) | CompileStatus::Errors(_)
        );
        let status_label = compile_status.label();
        let status_tip = tf(
            keys::TOOLTIP_TOOLBAR_BUILD_STATUS,
            &[("status", status_label.as_str().into())],
        );
        let is_ai_running = self.ai_session.streaming;
        let is_sandbox = self.active_tab_is_in_sandbox();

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
                        .when(is_sandbox, |row| {
                            row.child(
                                h_flex()
                                    .id("toolbar-sandbox-badge")
                                    .test_support()
                                    .accessibility_id("toolbar.sandbox-badge")
                                    .aria_label(t(keys::TOOLTIP_TOOLBAR_SANDBOX))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_TOOLBAR_SANDBOX)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .items_center()
                                    .child(
                                        Tag::warning().small().outline().child(
                                            h_flex()
                                                .items_center()
                                                .gap_1()
                                                .child(Icon::new(IconName::FlaskConical).size_3())
                                                .child(t(keys::STATUS_SANDBOX)),
                                        ),
                                    ),
                            )
                        })
                        .when(self.db_sync_progress.active, |row| {
                            let completed = self.db_sync_progress.completed;
                            let total = self.db_sync_progress.total.max(1);
                            let project = self
                                .db_sync_progress
                                .current_project
                                .as_deref()
                                .unwrap_or("");
                            let (label, tip) = if total > 1 {
                                (
                                    tf(
                                        keys::STATUS_DB_SYNCING_PROGRESS,
                                        &[
                                            ("completed", completed.min(total).into()),
                                            ("total", total.into()),
                                        ],
                                    ),
                                    tf(
                                        keys::TOOLTIP_TOOLBAR_DB_SYNC_PROGRESS,
                                        &[
                                            ("project", project.into()),
                                            ("completed", completed.min(total).into()),
                                            ("total", total.into()),
                                        ],
                                    ),
                                )
                            } else {
                                (
                                    t(keys::STATUS_DB_SYNCING),
                                    tf(
                                        keys::TOOLTIP_TOOLBAR_DB_SYNC,
                                        &[("project", project.into())],
                                    ),
                                )
                            };
                            row.child(
                                h_flex()
                                    .id("toolbar-db-sync")
                                    .test_support()
                                    .accessibility_id("toolbar.db-sync")
                                    .aria_label(tip.clone())
                                    .tooltip(text_tooltip(tip))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                    .items_center()
                                    .gap_1()
                                    .child(Spinner::new().xsmall().color(cx.theme().primary))
                                    .child(Tag::secondary().small().outline().child(label)),
                            )
                        })
                        .when(is_ai_running, |row| {
                            row.child(
                                h_flex()
                                    .id("toolbar-ai-editing")
                                    .accessibility_id("toolbar.ai-editing")
                                    .aria_label(t(keys::TOOLTIP_TOOLBAR_AI_EDITING))
                                    .tooltip(text_tooltip(t(keys::TOOLTIP_TOOLBAR_AI_EDITING)))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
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
                                .test_support()
                                .accessibility_id("toolbar.build-status")
                                .aria_label(status_tip.clone())
                                .tooltip(text_tooltip(status_tip))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .items_center()
                                .gap_1p5()
                                .when(has_diagnostics, |el| {
                                    el.cursor_pointer().hover(|s| s.opacity(0.85)).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.set_diagnostics_visible(true, cx);
                                        }),
                                    )
                                })
                                .child(status_icon)
                                .child(status_tag),
                        )
                        .child(self.render_toolbar_search_input(cx))
                        .child(with_tooltip(
                            "toolbar-history-tip",
                            t(keys::TOOLTIP_TOOLBAR_HISTORY),
                            Button::new("toolbar-toggle-history")
                                .accessibility_id("toolbar.toggle-history")
                                .accessibility_label(t(keys::TOOLTIP_TOOLBAR_HISTORY))
                                .xsmall()
                                .icon(IconName::Undo2)
                                .map(|b| {
                                    if self.show_history {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    }
                                })
                                .on_click(cx.listener(|this, _ev, _window, cx| {
                                    this.set_history_visible(!this.show_history, cx);
                                })),
                        )),
                ),
        )
    }

    fn render_toolbar_search_input(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.toolbar_search_focused
            || self.toolbar_search_open
            || !self.toolbar_search_query.is_empty();
        let width = if expanded { px(300.) } else { px(165.) };
        let has_query = !self.toolbar_search_query.is_empty();

        let suffix: AnyElement = if has_query {
            with_tooltip(
                "toolbar-search-clear-tip",
                t(keys::TOOLBAR_SEARCH_CLEAR_TOOLTIP),
                Button::new("toolbar-search-clear-btn")
                    .accessibility_id("toolbar.search.clear")
                    .accessibility_label(t(keys::TOOLBAR_SEARCH_CLEAR_TOOLTIP))
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_toolbar_search(window, cx);
                    })),
            )
            .into_any_element()
        } else {
            kbd_for_shortcut(FOCUS_SEARCH_SHORTCUT).into_any_element()
        };

        div()
            .id("toolbar-search-box")
            .aria_label(t(keys::TOOLBAR_SEARCH_ARIA_LABEL))
            .w(width)
            .pl_1()
            .on_key_down(cx.listener(Self::on_toolbar_search_key_down))
            .child(with_tooltip(
                "toolbar-search-tip",
                t(keys::TOOLBAR_SEARCH_TOOLTIP),
                Input::new(&self.toolbar_search_input)
                    .accessibility_id("toolbar.search.input")
                    .xsmall()
                    .w_full()
                    .prefix(
                        Icon::new(IconName::Search)
                            .xsmall()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .suffix(suffix),
            ))
    }

    fn render_toolbar_search_dropdown(&self, cx: &mut Context<Self>) -> AnyElement {
        let multi_project = self.model.projects.len() > 1;
        let has_projects = self
            .model
            .projects
            .iter()
            .any(|p| p.is_configured && !p.is_missing);

        let list_content: AnyElement = if !has_projects {
            div()
                .px_3()
                .py_4()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::TOOLBAR_SEARCH_NO_PROJECTS))
                .into_any_element()
        } else if self.toolbar_search_rows.is_empty() {
            div()
                .px_3()
                .py_4()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::TOOLBAR_SEARCH_NO_RESULTS))
                .into_any_element()
        } else {
            let list_h = (self.toolbar_search_rows.len() as f32 * 44.0 + 8.0).clamp(48.0, 400.0);
            let view = cx.entity().clone();
            div()
                .id("toolbar-search-results-list")
                .accessibility_id("toolbar.search.results")
                .relative()
                .w_full()
                .h(px(list_h))
                .child(
                    list(
                        self.toolbar_search_list_state.clone(),
                        move |ix, _window, cx| {
                            view.update(cx, |this, cx| {
                                this.render_virtual_toolbar_search_row(ix, multi_project, cx)
                            })
                        },
                    )
                    .size_full(),
                )
                .vertical_scrollbar(&self.toolbar_search_list_state)
                .into_any_element()
        };

        div()
            .id("toolbar-search-overlay")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_toolbar_search(window, cx);
                }),
            )
            .child(
                div()
                    .id("toolbar-search-dropdown")
                    .test_support()
                    .accessibility_id("toolbar.search.dropdown")
                    .aria_label(t(keys::TOOLBAR_SEARCH_ARIA_LABEL))
                    .absolute()
                    .top(px(38.))
                    .right_3()
                    .w(px(460.))
                    .occlude()
                    .bg(cx.theme().popover)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(px(8.))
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
                    .child(list_content),
            )
            .into_any_element()
    }

    fn render_virtual_toolbar_search_row(
        &self,
        ix: usize,
        multi_project: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.toolbar_search_rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let is_first = ix == 0;
        let is_last = ix + 1 == self.toolbar_search_rows.len();
        div()
            .w_full()
            .when(is_first, |el| el.pt_1())
            .when(is_last, |el| el.pb_1())
            .child(self.render_toolbar_search_row(ix, &row, multi_project, cx))
            .into_any_element()
    }

    fn render_toolbar_search_row(
        &self,
        ix: usize,
        row: &FlatSearchRow,
        multi_project: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            FlatSearchRow::GroupHeader {
                project_name,
                entry_key,
                ..
            } => h_flex()
                .w_full()
                .items_center()
                .gap_1p5()
                .px_3()
                .pt_2()
                .pb_0p5()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(entry_key.clone()),
                )
                .when(multi_project, |el| {
                    el.child(Tag::secondary().xsmall().child(project_name.clone()))
                })
                .into_any_element(),
            FlatSearchRow::Hit { item, indented } => {
                let is_selected = self.toolbar_search_selected_ix == Some(ix);
                let hit_clone = item.clone();
                let icon_name = icon_for_doc_type(item.hit.doc_type);
                let icon_color = search_doc_type_color(item.hit.doc_type, cx);
                let type_badge = search_doc_type_badge_label(item.hit.doc_type);
                let snippet = format_search_snippet(&item.hit.content, 80);
                let aria = format!("{} ({}) {}", item.hit.entry_key, item.hit.locale, snippet);

                h_flex()
                    .id(("toolbar-search-hit", ix))
                    .accessibility_id(format!("toolbar.search.result.{ix}"))
                    .aria_label(aria)
                    .w_full()
                    .items_center()
                    .gap_2()
                    .py_1p5()
                    .pr_3()
                    .when(*indented, |el| el.pl_6())
                    .when(!*indented, |el| el.pl_3())
                    .cursor_pointer()
                    .when(is_selected, |el| el.bg(cx.theme().list_active))
                    .hover(|s| s.bg(cx.theme().list_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.jump_to_search_hit(&hit_clone, window, cx);
                        }),
                    )
                    .child(Icon::new(icon_name).xsmall().text_color(icon_color))
                    .when(!*indented && !item.hit.entry_key.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(cx.theme().foreground)
                                .flex_shrink_0()
                                .child(item.hit.entry_key.clone()),
                        )
                    })
                    .when(!item.hit.locale.is_empty(), |el| {
                        el.child(Tag::secondary().xsmall().child(item.hit.locale.clone()))
                    })
                    .when_some(type_badge, |el, badge| {
                        el.child(Tag::primary().xsmall().outline().child(badge))
                    })
                    .when(!*indented && multi_project, |el| {
                        el.child(Tag::secondary().xsmall().child(item.project_name.clone()))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(snippet),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_project_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_ix = self.model.active_project_ix;
        let project_count = self.model.projects.len();
        let has_projects = project_count > 0;
        let tab_scroll = self.project_tabs_scroll.clone();
        let scroll_for_prepaint = self.project_tabs_scroll.clone();
        let scroll_for_menu = self.project_tabs_scroll.clone();
        let view_for_prepaint = cx.entity().downgrade();
        let view_for_menu = cx.entity().clone();
        let view_for_tab_menu = cx.entity().clone();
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
                        Self::defer_project_tabs_overflow(
                            view_for_prepaint.clone(),
                            overflows,
                            window,
                            cx,
                        );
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
                                let is_sandbox = is_in_sandbox(&proj.root_dir);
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
                                let tab_menu_view = view_for_tab_menu.clone();
                                let has_other_tabs = project_count > 1;

                                h_flex()
                                    .id(("project-tab", ix))
                                    .accessibility_id(format!("toolbar.project-tab.{ix}"))
                                    .aria_label(tab_tip.clone())
                                    .tooltip(text_tooltip(tab_tip))
                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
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
                                            .text_sm()
                                            .whitespace_nowrap()
                                            .when(is_active, |d| d.font_medium())
                                            .child(project_tab_label(proj)),
                                    )
                                    .when(is_sandbox, |tab| {
                                        tab.child(
                                            Icon::new(IconName::FlaskConical)
                                                .size_3()
                                                .text_color(cx.theme().warning),
                                        )
                                    })
                                    .when(is_ai_running, |tab| {
                                        tab.child(
                                            Icon::new(IconName::Bot)
                                                .size_3()
                                                .text_color(cx.theme().primary),
                                        )
                                    })
                                    .child(with_tooltip(
                                        ("close-proj-tab-tip", ix),
                                        close_tip.clone(),
                                        Button::new(("close-proj-tab", ix))
                                            .accessibility_id(format!(
                                                "toolbar.project-tab.{ix}.close"
                                            ))
                                            .accessibility_label(close_tip)
                                            .xsmall()
                                            .ghost()
                                            .icon(IconName::X)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.close_project_tab(ix, window, cx);
                                            })),
                                    ))
                                    .context_menu(move |menu, _window, _cx| {
                                        build_project_tab_context_menu(
                                            tab_menu_view.clone(),
                                            ix,
                                            has_other_tabs,
                                            menu,
                                        )
                                    })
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
                        .child(with_tooltip(
                            "overflow-project-tabs-tip",
                            t(keys::TOOLTIP_TOOLBAR_OVERFLOW_PROJECTS),
                            Button::new("overflow-project-tabs-btn")
                                .accessibility_id("toolbar.overflow-projects")
                                .accessibility_label(t(keys::TOOLTIP_TOOLBAR_OVERFLOW_PROJECTS))
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronRight)
                                .dropdown_menu(move |menu, _window, cx| {
                                    Self::build_overflow_projects_menu(
                                        &view_for_menu,
                                        &scroll_for_menu,
                                        menu,
                                        cx,
                                    )
                                })
                                .anchor(Anchor::TopRight),
                        )),
                )
            })
    }

    fn defer_project_tabs_overflow(
        weak: gpui_kit::WeakEntity<Self>,
        overflows: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(entity) = weak.upgrade() else {
            return;
        };
        if entity.read(cx).project_tabs_overflow == overflows {
            return;
        }
        window.defer(cx, move |_, cx| {
            _ = weak.update(cx, |studio, cx| {
                if studio.project_tabs_overflow != overflows {
                    studio.project_tabs_overflow = overflows;
                    cx.notify();
                }
            });
        });
    }

    fn build_overflow_projects_menu(
        view: &Entity<Self>,
        scroll: &ScrollHandle,
        mut menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        menu = menu.scrollable(true);
        let viewport = scroll.bounds();
        let studio = view.read(cx);
        let active = studio.model.active_project_ix;
        let all_items: Vec<(usize, String, bool)> = studio
            .model
            .projects
            .iter()
            .enumerate()
            .map(|(ix, proj)| {
                let label = project_tab_label(proj);
                let is_hidden = match scroll.bounds_for_item(ix) {
                    Some(item_bounds) if viewport.size.width > px(0.) => {
                        item_bounds.left() < viewport.left() + px(1.)
                            || item_bounds.right() > viewport.right() - px(1.)
                    }
                    _ => true,
                };
                (ix, label, is_hidden)
            })
            .collect();

        let has_hidden = all_items.iter().any(|(_, _, hidden)| *hidden);
        for (ix, label, hidden) in all_items {
            if has_hidden && !hidden {
                continue;
            }
            let view_click = view.clone();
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
        let watcher_paused = self.ai_session.is_watch_muted();

        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .when(watcher_paused, |col| {
                col.child(
                    h_flex()
                        .h(px(PANEL_HEADER_HEIGHT_PX))
                        .px_2p5()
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
                            let (
                                kind,
                                active_project_ix,
                                active_workspace_summary_ix,
                                is_missing_project,
                                has_config_error,
                                is_sandbox_node,
                            ) = {
                                let studio = view.read(cx);
                                let node_kind = studio.node_meta.get(&item_id).cloned();
                                let missing = matches!(
                                    node_kind,
                                    Some(TreeNodeKind::ProjectRoot { project_ix })
                                        if studio
                                            .model
                                            .projects
                                            .get(project_ix)
                                            .is_some_and(|p| p.is_missing)
                                );
                                let config_error = match node_kind {
                                    Some(TreeNodeKind::ProjectRoot { project_ix }) => studio
                                        .model
                                        .projects
                                        .get(project_ix)
                                        .is_some_and(|p| p.config_error.is_some()),
                                    Some(TreeNodeKind::WorkspaceRoot { workspace_ix }) => studio
                                        .model
                                        .workspaces
                                        .get(workspace_ix)
                                        .is_some_and(|w| w.config_error.is_some()),
                                    _ => false,
                                };
                                let is_sandbox = match node_kind {
                                    Some(TreeNodeKind::ProjectRoot { project_ix }) => studio
                                        .model
                                        .projects
                                        .get(project_ix)
                                        .is_some_and(|p| is_in_sandbox(&p.root_dir)),
                                    Some(TreeNodeKind::WorkspaceRoot { workspace_ix }) => studio
                                        .model
                                        .workspaces
                                        .get(workspace_ix)
                                        .is_some_and(|w| is_in_sandbox(&w.root_dir)),
                                    _ => false,
                                };
                                (
                                    node_kind,
                                    studio.model.active_project_ix,
                                    studio.model.active_workspace_summary_ix,
                                    missing,
                                    config_error,
                                    is_sandbox,
                                )
                            };
                            let kind = kind.as_ref();
                            let is_workspace_root =
                                matches!(kind, Some(TreeNodeKind::WorkspaceRoot { .. }));
                            let is_active_scope = match kind {
                                Some(TreeNodeKind::WorkspaceRoot { workspace_ix }) => {
                                    active_workspace_summary_ix == Some(*workspace_ix)
                                }
                                Some(TreeNodeKind::ProjectRoot { project_ix }) => {
                                    active_workspace_summary_ix.is_none()
                                        && active_project_ix == Some(*project_ix)
                                }
                                _ => false,
                            };
                            let label_color = if selected || is_active_scope {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            };
                            let row_a11y_label = match kind {
                                Some(TreeNodeKind::WorkspaceRoot { .. }) => tf(
                                    keys::TOOLTIP_TREE_WORKSPACE,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::ProjectRoot { .. }) => tf(
                                    keys::TOOLTIP_TREE_PROJECT,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(TreeNodeKind::LocaleFolder { locale, .. }) => tf(
                                    keys::TOOLTIP_TREE_LOCALE,
                                    &[("locale", locale.as_str().into())],
                                ),
                                Some(TreeNodeKind::SourceFile { .. }) => tf(
                                    keys::TOOLTIP_TREE_SOURCE_FILE,
                                    &[("name", item_label.as_str().into())],
                                ),
                                Some(
                                    TreeNodeKind::GlossariesRoot { .. }
                                    | TreeNodeKind::WorkspaceGlossariesRoot { .. },
                                ) => t(keys::TREE_GLOSSARIES_ROOT),
                                Some(
                                    TreeNodeKind::GlossaryItem { .. }
                                    | TreeNodeKind::WorkspaceGlossaryItem { .. },
                                ) => item_label.clone(),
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
                            let icon = tree_node_icon(kind, entry.is_expanded());
                            let indent = px((entry.depth() as f32) * 14.0 + 6.0);
                            let view_handle = view.clone();
                            let clicked_id = item_id.clone();

                            ListItem::new(ix)
                                .accessibility_id(format!("sidebar.tree.item.{item_id}"))
                                .accessibility_label(row_a11y_label)
                                .h(px(26.))
                                .pl(indent)
                                .pr_1p5()
                                .selected(selected)
                                .on_click(move |_, window, cx| {
                                    Self::handle_tree_item_click(
                                        &view_handle,
                                        &clicked_id,
                                        window,
                                        cx,
                                    );
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .items_center()
                                        .gap_1p5()
                                        .child(Icon::new(icon).size_3p5().text_color(
                                            if is_workspace_root {
                                                cx.theme().primary
                                            } else {
                                                cx.theme().muted_foreground
                                            },
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_sm()
                                                .text_color(label_color)
                                                .when(is_workspace_root, |d| d.font_semibold())
                                                .truncate()
                                                .child(entry.item().label.clone()),
                                        )
                                        .when(is_sandbox_node, |row| {
                                            row.child(
                                                div()
                                                    .id(("tree-sandbox-badge", ix))
                                                    .test_support()
                                                    .accessibility_id(format!(
                                                        "sidebar.tree.item.{item_id}.sandbox"
                                                    ))
                                                    .tooltip(text_tooltip(t(
                                                        keys::TOOLTIP_TOOLBAR_SANDBOX,
                                                    )))
                                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                    .flex_shrink_0()
                                                    .child(
                                                        Icon::new(IconName::FlaskConical)
                                                            .size_3p5()
                                                            .text_color(cx.theme().warning),
                                                    ),
                                            )
                                        })
                                        .when(is_missing_project, |row| {
                                            row.child(
                                                div()
                                                    .id(("tree-missing-warn", ix))
                                                    .test_support()
                                                    .accessibility_id(format!(
                                                        "sidebar.tree.item.{item_id}.missing"
                                                    ))
                                                    .tooltip(text_tooltip(t(
                                                        keys::TOOLTIP_TREE_PROJECT_MISSING,
                                                    )))
                                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                    .flex_shrink_0()
                                                    .child(
                                                        Icon::new(IconName::TriangleAlert)
                                                            .size_3p5()
                                                            .text_color(cx.theme().warning),
                                                    ),
                                            )
                                        })
                                        .when(!is_missing_project && has_config_error, |row| {
                                            row.child(
                                                div()
                                                    .id(("tree-config-error-warn", ix))
                                                    .test_support()
                                                    .accessibility_id(format!(
                                                        "sidebar.tree.item.{item_id}.config-error"
                                                    ))
                                                    .tooltip(text_tooltip(t(
                                                        keys::TOOLTIP_TREE_CONFIG_ERROR,
                                                    )))
                                                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                                    .flex_shrink_0()
                                                    .child(
                                                        Icon::new(IconName::TriangleAlert)
                                                            .size_3p5()
                                                            .text_color(cx.theme().warning),
                                                    ),
                                            )
                                        }),
                                )
                        })
                        .context_menu(
                            move |_, entry, menu, window, cx| {
                                let item_id = entry.item().id.to_string();
                                build_tree_context_menu(
                                    view_ctx.clone(),
                                    &item_id,
                                    menu,
                                    window,
                                    cx,
                                )
                            },
                        ),
                    )
                    .into_any_element()
            })
            .child(self.render_sidebar_status_bar(cx))
    }

    fn render_sidebar_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .id("sidebar-command-palette-hint")
            .test_support()
            .accessibility_id("sidebar.status-bar.command-palette")
            .aria_label(t(keys::TOOLTIP_SIDEBAR_COMMAND_PALETTE))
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
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(t(keys::SIDEBAR_STATUS_COMMAND_PALETTE)),
            )
            .child(kbd_for_shortcut(COMMAND_PALETTE_SHORTCUT))
    }

    fn handle_tree_item_click(
        view: &Entity<Self>,
        clicked_id: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        let stop = view.update(cx, |studio, cx| {
            studio.on_tree_item_activated(clicked_id, window, cx)
        });
        if stop {
            cx.stop_propagation();
        }
    }

    fn render_center_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_workspace_summary = self.model.is_viewing_workspace_summary();
        let is_workspace_config = is_workspace_summary && self.editing_workspace_config;
        let is_project_summary = self.model.is_viewing_project_summary();
        let is_summary = (is_workspace_summary && !is_workspace_config) || is_project_summary;
        let is_output = self.model.is_viewing_output();
        let is_ai_running = self.ai_session.streaming;
        let is_ai_locked = !is_workspace_summary && self.is_active_project_ai_locked();
        let is_config_file = !is_workspace_summary && self.is_active_config_file();
        let config_mode = self.effective_config_editor_mode();

        let (status_path, status_locale, status_language, output_format_label) = if let Some(ws_ix) =
            self.model.active_workspace_summary_ix
            && let Some(ws) = self.model.workspaces.get(ws_ix)
        {
            let member_count = self.model.workspace_member_project_indices(ws_ix).len();
            let projects_badge = tf(
                keys::SUMMARY_WORKSPACE_PROJECTS_COUNT,
                &[("count", member_count.into())],
            );
            let label = if is_workspace_config {
                t(keys::WS_CONFIG_EDITOR_TITLE)
            } else {
                t(keys::SUMMARY_WORKSPACE_VIEW_LABEL)
            };
            (ws.name.clone(), None, Some(label), Some(projects_badge))
        } else if is_project_summary {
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
            let lang_label = PolyglotLanguage::from_target_file(target.format, &file.relative_path)
                .display_name();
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
            .when(is_ai_running, |col| {
                col.child(
                    h_flex()
                        .h(px(PANEL_HEADER_HEIGHT_PX))
                        .px_3()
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
                        .child(with_tooltip(
                            "ai-control-banner-stop-tip",
                            t(keys::TOOLTIP_EDITOR_AI_STOP),
                            Button::new("ai-control-banner-stop-btn")
                                .accessibility_id("editor.ai-lock.stop")
                                .xsmall()
                                .danger()
                                .icon(IconName::Square)
                                .label(t(keys::AI_CHAT_STOP_BTN))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.stop_active_ai_turn(window, cx);
                                })),
                        )),
                )
            })
            .child(
                if let Some((proj_ix, name, path_str)) = (!is_workspace_summary)
                    .then(|| {
                        self.model.active_project_ix.and_then(|ix| {
                            self.model
                                .projects
                                .get(ix)
                                .filter(|p| p.is_missing)
                                .map(|p| {
                                    (
                                        ix,
                                        p.config.project.name.clone(),
                                        p.root_dir.display().to_string(),
                                    )
                                })
                        })
                    })
                    .flatten()
                {
                    self.render_missing_project_state(proj_ix, name, path_str, cx)
                } else if is_workspace_config {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(self.workspace_config_editor.clone())
                        .into_any_element()
                } else if is_summary {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(self.project_summary.clone())
                        .into_any_element()
                } else if matches!(
                    self.model
                        .active_project()
                        .and_then(|p| p.active_doc.as_ref()),
                    Some(ActiveDocument::Glossary { .. })
                ) {
                    div()
                        .id("editor-glossary-wrap")
                        .accessibility_id("editor.glossary")
                        .flex_1()
                        .min_h_0()
                        .child(self.glossary_view.clone())
                        .into_any_element()
                } else if is_output {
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
                } else if is_config_file {
                    let config_err = self
                        .model
                        .active_project()
                        .and_then(|p| p.config_error.clone());
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .child(self.render_project_config_header(config_mode, cx))
                        .child(if config_mode == ConfigEditorMode::Gui {
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(self.config_editor.clone())
                                .into_any_element()
                        } else {
                            v_flex()
                                .flex_1()
                                .min_h_0()
                                .when_some(config_err, |col, err| {
                                    col.child(
                                        h_flex()
                                            .w_full()
                                            .px_3()
                                            .py_2()
                                            .gap_2()
                                            .items_start()
                                            .border_b_1()
                                            .border_color(cx.theme().danger.opacity(0.45))
                                            .bg(cx.theme().danger.opacity(0.10))
                                            .child(
                                                Icon::new(IconName::TriangleAlert)
                                                    .size_4()
                                                    .mt(px(1.))
                                                    .text_color(cx.theme().danger),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .text_color(cx.theme().danger)
                                                    .child(err),
                                            ),
                                    )
                                })
                                .child(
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
                                        ),
                                )
                                .into_any_element()
                        })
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
                    self.render_launch_view(cx)
                },
            )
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
                            .when_some(output_format_label, |row, label| {
                                row.child(Tag::secondary().small().child(label))
                            }),
                    ),
            )
    }

    fn probe_sandbox_download_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if sandbox_exists() {
            return;
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Option<u64>>();
        let handle = self.tokio_rt.spawn(async move {
            let size = probe_sandbox_size(env!("CARGO_PKG_VERSION")).await;
            let _ = tx.send(size);
        });
        let abort_guard = AbortOnDrop(handle.abort_handle());
        self._sandbox_size_task = Some(cx.spawn_in(window, async move |this, cx| {
            let _abort_guard = abort_guard;
            if let Some(Some(bytes)) = rx.recv().await {
                let _ = this.update(cx, |studio, cx| {
                    studio.sandbox_download_bytes = Some(bytes);
                    cx.notify();
                });
            }
        }));
    }

    fn open_or_download_sandbox(
        &mut self,
        force_reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sandbox_progress.is_busy() {
            return;
        }
        let dest_dir = match sandbox_dir() {
            Ok(dir) => dir,
            Err(err) => {
                Self::open_error_dialog(
                    t(keys::DIALOG_SANDBOX_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
                return;
            }
        };

        if !force_reset && dest_dir.join("polyglot.toml").is_file() {
            if let Err(err) = self.open_project_path(&dest_dir, window, cx) {
                Self::open_error_dialog(
                    t(keys::DIALOG_SANDBOX_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
            }
            return;
        }

        self.sandbox_progress = SandboxProgress::Downloading {
            downloaded: 0,
            total: self.sandbox_download_bytes,
        };
        cx.notify();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<SandboxChannelMsg>();
        let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<SandboxProgress>();
        let tx_fwd = tx.clone();
        let fwd_handle = self.tokio_rt.spawn(async move {
            while let Some(p) = prog_rx.recv().await {
                let _ = tx_fwd.send(SandboxChannelMsg::Progress(p));
            }
        });
        let dl_handle = self.tokio_rt.spawn(async move {
            let result =
                download_and_extract_sandbox(env!("CARGO_PKG_VERSION"), dest_dir, prog_tx).await;
            let _ = tx.send(SandboxChannelMsg::Done {
                result,
                force_reset,
            });
        });
        let abort_fwd = AbortOnDrop(fwd_handle.abort_handle());
        let abort_dl = AbortOnDrop(dl_handle.abort_handle());

        self.sandbox_task = Some(cx.spawn_in(window, async move |this, cx| {
            let (_a1, _a2) = (abort_fwd, abort_dl);
            while let Some(msg) = rx.recv().await {
                let done = this
                    .update_in(cx, |studio, window, cx| {
                        studio.handle_sandbox_msg(msg, window, cx)
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }));
    }

    fn handle_sandbox_msg(
        &mut self,
        msg: SandboxChannelMsg,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match msg {
            SandboxChannelMsg::Progress(progress) => {
                self.sandbox_progress = progress;
                cx.notify();
                false
            }
            SandboxChannelMsg::Done {
                result,
                force_reset,
            } => {
                self.handle_sandbox_ready(result, force_reset, window, cx);
                true
            }
        }
    }

    fn open_translation_store(&self) -> Result<TranslationStore, polyglot_lib::PolyglotError> {
        match self.db_path.as_deref() {
            Some(path) => TranslationStore::open_at(path),
            None => TranslationStore::open_default(),
        }
    }

    fn close_loaded_items_under_root(
        &mut self,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(root));
        self.db_sync_task = None;
        self.db_sync_queue.retain(|job| {
            let job_canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(
                &job.root_dir,
            ));
            !job_canon.starts_with(&canon)
        });
        self.toolbar_search_task = None;
        self.toolbar_search_open = false;
        self.toolbar_search_rows.clear();
        self.toolbar_search_selected_ix = None;

        let ws_indices: Vec<usize> = self
            .model
            .workspaces
            .iter()
            .enumerate()
            .filter_map(|(ix, ws)| {
                let ws_canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(
                    &ws.root_dir,
                ));
                ws_canon.starts_with(&canon).then_some(ix)
            })
            .collect();
        for ws_ix in ws_indices.into_iter().rev() {
            self.close_workspace(ws_ix, window, cx);
        }
        let proj_indices: Vec<usize> = self
            .model
            .projects
            .iter()
            .enumerate()
            .filter_map(|(ix, proj)| {
                let p_canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(
                    &proj.root_dir,
                ));
                p_canon.starts_with(&canon).then_some(ix)
            })
            .collect();
        for proj_ix in proj_indices.into_iter().rev() {
            self.close_project_tab(proj_ix, window, cx);
        }

        if self.db_sync_queue.is_empty() {
            self.db_sync_progress = DbSyncProgress::default();
        } else {
            self.db_sync_progress = DbSyncProgress {
                active: true,
                completed: 0,
                total: self.db_sync_queue.len(),
                current_project: None,
            };
            self.pump_db_sync_queue(window, cx);
        }
    }

    fn handle_sandbox_ready(
        &mut self,
        res: anyhow::Result<PathBuf>,
        force_reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sandbox_progress = SandboxProgress::Idle;
        self.sandbox_task = None;
        match res {
            Ok(path) => {
                if force_reset {
                    self.close_loaded_items_under_root(&path, window, cx);
                    match self
                        .open_translation_store()
                        .and_then(|mut store| store.delete_workspace_data(&path))
                    {
                        Ok(report) => {
                            info!(
                                projects = report.projects_deleted,
                                glossaries = report.glossaries_deleted,
                                tm_segments = report.tm_segments_deleted,
                                search_docs = report.search_documents_deleted,
                                "purged SQLite data for reset sandbox"
                            );
                        }
                        Err(err) => {
                            warn!(error = %err, "failed to purge SQLite data while resetting sandbox");
                        }
                    }
                }
                if let Err(err) = self.open_project_path(&path, window, cx) {
                    Self::open_error_dialog(
                        t(keys::DIALOG_SANDBOX_ERROR_TITLE),
                        err.to_string(),
                        window,
                        cx,
                    );
                }
            }
            Err(err) => {
                Self::open_error_dialog(
                    t(keys::DIALOG_SANDBOX_ERROR_TITLE),
                    err.to_string(),
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn render_empty_sandbox_cta(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.sandbox_progress.is_busy() {
            return self.render_sandbox_progress_bar(cx);
        }

        if sandbox_exists() {
            return h_flex()
                .mt_3()
                .items_center()
                .justify_center()
                .gap_2()
                .child(with_tooltip(
                    "empty-sandbox-open-tip",
                    t(keys::TOOLTIP_EMPTY_SANDBOX_OPEN),
                    Button::new("empty-sandbox-open-btn")
                        .accessibility_id("editor.empty.open-sandbox")
                        .small()
                        .ghost()
                        .text_xs()
                        .icon(IconName::FlaskConical)
                        .label(t(keys::EDITOR_EMPTY_SANDBOX_OPEN))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_or_download_sandbox(false, window, cx);
                        })),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("·"),
                )
                .child(with_tooltip(
                    "empty-sandbox-reset-tip",
                    t(keys::TOOLTIP_EMPTY_SANDBOX_RESET),
                    Button::new("empty-sandbox-reset-btn")
                        .accessibility_id("editor.empty.reset-sandbox")
                        .small()
                        .ghost()
                        .text_xs()
                        .label(t(keys::EDITOR_EMPTY_SANDBOX_RESET))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_or_download_sandbox(true, window, cx);
                        })),
                ))
                .into_any_element();
        }

        let size_label = match self.sandbox_download_bytes {
            Some(bytes) => format!("({})", format_download_size(bytes)),
            None => format!("(~{})", format_download_size(FALLBACK_SANDBOX_SIZE_BYTES)),
        };

        h_flex()
            .mt_3()
            .items_center()
            .justify_center()
            .gap_1p5()
            .child(with_tooltip(
                "empty-sandbox-download-tip",
                t(keys::TOOLTIP_EMPTY_SANDBOX_DOWNLOAD),
                Button::new("empty-sandbox-download-btn")
                    .accessibility_id("editor.empty.open-sandbox")
                    .small()
                    .ghost()
                    .text_xs()
                    .icon(IconName::FlaskConical)
                    .label(t(keys::EDITOR_EMPTY_SANDBOX_DOWNLOAD))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_or_download_sandbox(false, window, cx);
                    })),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(size_label),
            )
            .into_any_element()
    }

    fn cancel_sandbox_download(&mut self, cx: &mut Context<Self>) {
        self.sandbox_task = None;
        self.sandbox_progress = SandboxProgress::Idle;
        cx.notify();
    }

    fn render_sandbox_progress_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let frac = self.sandbox_progress.fraction();
        let is_downloading = matches!(self.sandbox_progress, SandboxProgress::Downloading { .. });
        let label = match self.sandbox_progress {
            SandboxProgress::Downloading {
                downloaded,
                total: Some(total),
            } if total > 0 => {
                let pct = ((downloaded as f64 / total as f64) * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as u64;
                tf(
                    keys::EDITOR_EMPTY_SANDBOX_DOWNLOADING,
                    &[("percent", pct.to_string().into())],
                )
            }
            SandboxProgress::Downloading { .. } => {
                t(keys::EDITOR_EMPTY_SANDBOX_DOWNLOADING_INDETERMINATE)
            }
            SandboxProgress::Extracting { current, total } => tf(
                keys::EDITOR_EMPTY_SANDBOX_EXTRACTING,
                &[
                    ("current", current.to_string().into()),
                    ("total", total.to_string().into()),
                ],
            ),
            SandboxProgress::Idle => String::new(),
        };

        v_flex()
            .w(px(380.))
            .max_w_full()
            .mt_3()
            .gap_1p5()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(label),
                    )
                    .when(is_downloading, |row| {
                        row.child(with_tooltip(
                            "empty-sandbox-cancel-tip",
                            t(keys::TOOLTIP_EMPTY_SANDBOX_CANCEL),
                            Button::new("empty-sandbox-cancel-btn")
                                .accessibility_id("editor.empty.cancel-sandbox")
                                .accessibility_label(t(keys::DIALOG_CANCEL_BTN))
                                .xsmall()
                                .ghost()
                                .label(t(keys::DIALOG_CANCEL_BTN))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_sandbox_download(cx);
                                })),
                        ))
                    }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(6.))
                    .overflow_hidden()
                    .rounded(px(3.))
                    .bg(cx.theme().secondary)
                    .child(
                        div()
                            .h_full()
                            .w(gpui_kit::relative(frac))
                            .rounded(px(3.))
                            .bg(cx.theme().primary),
                    ),
            )
            .into_any_element()
    }

    fn render_empty_recent_project_row(
        &self,
        ix: usize,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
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
            .into_any_element()
    }

    fn render_project_config_header(
        &self,
        config_mode: ConfigEditorMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let can_close = self
            .model
            .active_project()
            .is_some_and(|p| p.is_configured && p.config_error.is_none());
        let active_proj_ix = self.model.active_project_ix;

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
                        Icon::new(IconName::FileCog)
                            .size_4()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(t(keys::CONFIG_EDITOR_TITLE)),
                    )
                    .child(Tag::secondary().small().outline().child("polyglot.toml")),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(self.render_config_mode_tabs(config_mode, cx))
                    .child(with_tooltip(
                        "project-config-close-tip",
                        t(keys::TOOLTIP_CONFIG_CLOSE),
                        Button::new("project-config-close-btn")
                            .accessibility_id("config.close")
                            .accessibility_label(t(keys::WS_CONFIG_CLOSE_BTN))
                            .xsmall()
                            .ghost()
                            .icon(IconName::X)
                            .disabled(!can_close)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(proj_ix) = active_proj_ix {
                                    this.open_project_overview(proj_ix, window, cx);
                                }
                            })),
                    )),
            )
    }

    fn render_config_mode_tabs(
        &self,
        config_mode: ConfigEditorMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected_ix = match config_mode {
            ConfigEditorMode::Gui => 0,
            ConfigEditorMode::Toml => 1,
        };
        TabBar::new("config-editor-mode-tabs")
            .segmented()
            .xsmall()
            .selected_index(selected_ix)
            .child(
                Tab::new()
                    .accessibility_id("editor.config-mode.gui")
                    .aria_label(t(keys::CONFIG_MODE_GUI))
                    .tooltip(text_tooltip(t(keys::TOOLTIP_CONFIG_MODE_GUI)))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .label(t(keys::CONFIG_MODE_GUI)),
            )
            .child(
                Tab::new()
                    .accessibility_id("editor.config-mode.toml")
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
                this.set_config_editor_mode(next, window, cx);
            }))
    }

    fn render_diagnostics_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let diagnostics = self.model.active_diagnostics();
        let last_err = self.model.last_compile_error().map(str::to_owned);
        let project_root = self.model.active_project().map(|p| p.root_dir.clone());
        let (err_count, warn_count) = grouped_diagnostic_counts(&diagnostics);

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
            .child(self.render_diagnostics_list_body(diagnostics, last_err, project_root, cx))
    }

    fn render_diagnostics_list_body(
        &self,
        diagnostics: Vec<polyglot_lib::CompilerDiagnostic>,
        last_err: Option<String>,
        project_root: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = build_diagnostic_rows(
            &diagnostics,
            last_err.as_deref(),
            &self.expanded_diagnostic_groups,
        );
        let total_items = rows.len();
        if self.diagnostics_list_state.item_count() != total_items {
            self.diagnostics_list_state.reset(total_items);
        }

        if total_items == 0 {
            return div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(
                    div()
                        .id("diagnostics-scroll")
                        .size_full()
                        .p_4()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(keys::DIAGNOSTICS_EMPTY)),
                )
                .into_any_element();
        }

        let rows = Arc::new(rows);
        let view = cx.entity().clone();
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .id("diagnostics-scroll")
                    .accessibility_id("diagnostics.list")
                    .relative()
                    .size_full()
                    .child(
                        list(
                            self.diagnostics_list_state.clone(),
                            move |ix, _window, cx| {
                                let rows = Arc::clone(&rows);
                                let project_root = project_root.clone();
                                view.update(cx, |this, cx| {
                                    this.render_virtual_diagnostic_row(
                                        ix,
                                        total_items,
                                        &rows,
                                        project_root.as_deref(),
                                        cx,
                                    )
                                })
                            },
                        )
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.diagnostics_list_state),
            )
            .into_any_element()
    }

    fn render_virtual_diagnostic_row(
        &self,
        ix: usize,
        total_items: usize,
        rows: &[DiagnosticListRow],
        project_root: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_first = ix == 0;
        let is_last = ix + 1 == total_items;
        let connects_below = matches!(
            rows.get(ix),
            Some(
                DiagnosticListRow::GroupHeader { expanded: true, .. }
                    | DiagnosticListRow::GroupChild {
                        is_last_child: false,
                        ..
                    }
            )
        );
        let inner = match rows.get(ix) {
            Some(DiagnosticListRow::CompileError(msg)) => h_flex()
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
                .child(div().flex_1().min_w_0().text_xs().child(msg.clone()))
                .into_any_element(),
            Some(DiagnosticListRow::Single { diag_ix, diag }) => {
                self.render_diagnostic_row(*diag_ix, diag, project_root, None, cx)
            }
            Some(DiagnosticListRow::GroupHeader {
                group_key,
                representative,
                locales,
                count,
                expanded,
            }) => self.render_diagnostic_group_header(
                ix,
                group_key,
                representative,
                locales,
                *count,
                *expanded,
                cx,
            ),
            Some(DiagnosticListRow::GroupChild {
                is_last_child,
                diag,
                ..
            }) => self.render_diagnostic_row(ix, diag, project_root, Some(*is_last_child), cx),
            None => div().into_any_element(),
        };
        div()
            .w_full()
            .px_2()
            .when(is_first, |el| el.pt_2())
            .pb(if connects_below {
                px(0.)
            } else if is_last {
                px(8.)
            } else {
                px(6.)
            })
            .child(inner)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_diagnostic_group_header(
        &self,
        ix: usize,
        group_key: &DiagnosticGroupKey,
        representative: &polyglot_lib::CompilerDiagnostic,
        locales: &[String],
        count: usize,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_err = group_key.severity == Severity::Error;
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
        let chevron = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let code_label = SharedString::from(group_key.code.as_str());
        let target_label = group_key
            .target_id
            .as_deref()
            .map(|id| SharedString::from(format!("target:{id}")));
        let msg_id_label = group_key
            .message_id
            .as_deref()
            .map(|id| SharedString::from(id.to_string()));
        let locales_preview = format_locales_preview(locales, 3);
        let locales_badge = if locales.is_empty() {
            None
        } else if locales.len() <= 3 {
            Some(SharedString::from(locales_preview.clone()))
        } else {
            Some(SharedString::from(tf(
                keys::DIAGNOSTICS_GROUP_LOCALES_COUNT,
                &[("count", locales.len().into())],
            )))
        };
        let summary_text: SharedString = match group_key.code {
            polyglot_lib::WarningCode::MissingLocaleMessage => SharedString::from(tf(
                keys::DIAGNOSTICS_MISSING_IN_LOCALES,
                &[
                    (
                        "key",
                        group_key.message_id.as_deref().unwrap_or_default().into(),
                    ),
                    ("count", locales.len().max(count).into()),
                    ("locales", locales_preview.as_str().into()),
                ],
            )),
            polyglot_lib::WarningCode::UnsupportedComment => SharedString::from(tf(
                keys::DIAGNOSTICS_OMITTED_COMMENTS_GROUP,
                &[
                    ("count", locales.len().max(count).into()),
                    ("locales", locales_preview.as_str().into()),
                ],
            )),
            _ => SharedString::from(representative.message.clone()),
        };
        let tip = if expanded {
            t(keys::TOOLTIP_DIAGNOSTICS_GROUP_COLLAPSE)
        } else {
            tf(
                keys::TOOLTIP_DIAGNOSTICS_GROUP_EXPAND,
                &[("count", count.into())],
            )
        };
        let toggle_key = group_key.clone();

        v_flex()
            .id(("diag-group", ix))
            .accessibility_id(format!("diagnostics.group.{ix}"))
            .aria_label(summary_text.clone())
            .tooltip(text_tooltip(tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .gap_1()
            .px_2p5()
            .py_1p5()
            .when(!expanded, |el| el.rounded(cx.theme().radius))
            .when(expanded, |el| el.rounded_t(cx.theme().radius))
            .border_1()
            .border_color(cx.theme().border.opacity(0.6))
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().accent))
            .on_click(cx.listener(move |studio, _, _, cx| {
                studio.toggle_diagnostic_group(toggle_key.clone(), cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(chevron)
                                    .size_3()
                                    .flex_none()
                                    .text_color(cx.theme().muted_foreground),
                            )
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
                                    .font_family(cx.theme().mono_font_family.clone())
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
                            .when_some(locales_badge, |row, loc| {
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
                                        .min_w_0()
                                        .truncate()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .child(msg_id),
                                )
                            }),
                    )
                    .child(Tag::secondary().small().child(count.to_string())),
            )
            .child(
                div()
                    .pl_5()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(summary_text),
            )
            .into_any_element()
    }

    fn render_diagnostic_row(
        &self,
        ix: usize,
        diag: &polyglot_lib::CompilerDiagnostic,
        project_root: Option<&Path>,
        group_child_last: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let location_text = diag
            .file
            .as_ref()
            .map(|file| format_diagnostic_location(file, project_root, diag.line, diag.column));
        let diag_span = diag.primary_span().or_else(|| {
            diag.related
                .iter()
                .find(|r| r.span.file.is_some())
                .map(|r| r.span.clone())
        });
        let tip_location = location_text.clone().or_else(|| {
            diag_span.as_ref().and_then(|s| {
                s.file
                    .as_ref()
                    .map(|f| format_diagnostic_location(f, project_root, s.line, s.column))
            })
        });
        let diag_tip = if let Some(ref loc) = tip_location {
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
        let help_text = diag.help.as_ref().map(|h| SharedString::from(h.clone()));
        let related_elements = self.render_diagnostic_related_links(ix, diag, project_root, cx);

        let card_border = cx.theme().border.opacity(0.6);
        let radius = cx.theme().radius;

        v_flex()
            .id(("diag-row", ix))
            .accessibility_id(if group_child_last.is_some() {
                format!("diagnostics.group.child.{ix}")
            } else {
                format!("diagnostics.row.{ix}")
            })
            .aria_label(diag_tip.clone())
            .tooltip(text_tooltip(diag_tip))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .gap_1()
            .py_1p5()
            .map(|row| match group_child_last {
                Some(is_last_child) => row
                    .pl_6()
                    .pr_2p5()
                    .bg(cx.theme().secondary.opacity(0.22))
                    .border_l_1()
                    .border_r_1()
                    .border_b_1()
                    .border_color(card_border)
                    .when(is_last_child, |r| r.rounded_b(radius)),
                None => row
                    .px_2p5()
                    .rounded(radius)
                    .border_1()
                    .border_color(card_border),
            })
            .hover(|s| s.bg(cx.theme().accent))
            .when_some(diag_span, |row, span| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |studio, _, window, cx| {
                        studio.jump_to_span(&span, window, cx);
                    }))
            })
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
                            .font_family(cx.theme().mono_font_family.clone())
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
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(msg_id),
                        )
                    }),
            )
            .child(
                div()
                    .pl_5()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(message_text),
            )
            .when_some(location_text, |col, loc| {
                col.child(
                    div()
                        .pl_5()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .whitespace_nowrap()
                        .text_color(cx.theme().muted_foreground)
                        .child(loc),
                )
            })
            .children(related_elements)
            .when_some(help_text, |col, help| {
                col.child(
                    div()
                        .pl_5()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("help: {help}")),
                )
            })
            .into_any_element()
    }

    fn render_diagnostic_related_links(
        &self,
        row_ix: usize,
        diag: &polyglot_lib::CompilerDiagnostic,
        project_root: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut links = Vec::new();
        for (rel_ix, rel) in diag.related.iter().enumerate() {
            let Some(file) = rel.span.file.as_ref() else {
                continue;
            };
            let loc =
                format_diagnostic_location(file, project_root, rel.span.line, rel.span.column);
            let tip = tf(
                keys::TOOLTIP_DIAGNOSTICS_RELATED,
                &[("location", loc.as_ref().into())],
            );
            let rel_span = rel.span.clone();
            let label = SharedString::from(format!("↳ {} · {}", rel.label, loc));
            links.push(
                div()
                    .id(("diag-rel", row_ix * 1024 + rel_ix))
                    .accessibility_id(format!("diagnostics.row.{row_ix}.related.{rel_ix}"))
                    .aria_label(tip.clone())
                    .tooltip(text_tooltip(tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .pl_5()
                    .py_0p5()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.theme().primary)
                    .hover(|s| s.underline())
                    .on_click(cx.listener(move |studio, _, window, cx| {
                        cx.stop_propagation();
                        studio.jump_to_span(&rel_span, window, cx);
                    }))
                    .child(label)
                    .into_any_element(),
            );
        }
        links
    }

    fn render_missing_project_state(
        &self,
        proj_ix: usize,
        project_name: String,
        path_str: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .id("editor-missing-project")
            .test_support()
            .accessibility_id("editor.missing-project")
            .flex_1()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size_8()
                    .text_color(cx.theme().warning),
            )
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(t(keys::EDITOR_MISSING_PROJECT_HEADING)),
            )
            .child(
                div()
                    .max_w(px(440.))
                    .text_xs()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        keys::EDITOR_MISSING_PROJECT_BODY,
                        &[("name", project_name.into()), ("path", path_str.into())],
                    )),
            )
            .child(with_tooltip(
                "missing-project-close-tip",
                t(keys::TOOLTIP_EDITOR_MISSING_PROJECT_CLOSE),
                Button::new("missing-project-close-btn")
                    .accessibility_id("editor.missing-project.close")
                    .small()
                    .outline()
                    .icon(IconName::X)
                    .label(t(keys::EDITOR_MISSING_PROJECT_CLOSE_BTN))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_project_tab(proj_ix, window, cx);
                    })),
            ))
            .into_any_element()
    }

    fn render_launch_view(&self, cx: &mut Context<Self>) -> AnyElement {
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
                    .child(with_tooltip(
                        "empty-open-tip",
                        t(keys::TOOLTIP_EDITOR_EMPTY_OPEN),
                        Button::new("empty-open-btn")
                            .accessibility_id("editor.empty.open-project")
                            .small()
                            .text_xs()
                            .primary()
                            .icon(IconName::FolderOpen)
                            .label(t(keys::EDITOR_EMPTY_OPEN_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_open_project_click(window, cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "empty-new-tip",
                        t(keys::TOOLTIP_EDITOR_EMPTY_NEW),
                        Button::new("empty-new-btn")
                            .accessibility_id("editor.empty.new-project")
                            .small()
                            .text_xs()
                            .secondary()
                            .icon(IconName::FilePlus)
                            .label(t(keys::EDITOR_EMPTY_NEW_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_new_project_click(window, cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "empty-import-tip",
                        t(keys::TOOLTIP_EMPTY_IMPORT),
                        Button::new("empty-import-btn")
                            .accessibility_id("editor.empty.import-localizations")
                            .small()
                            .text_xs()
                            .secondary()
                            .icon(IconName::FolderOpen)
                            .label(t(keys::EDITOR_EMPTY_IMPORT_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_import_wizard(window, cx);
                            })),
                    )),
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
                        .w(px(380.))
                        .max_w_full()
                        .mt_4()
                        .overflow_hidden()
                        .rounded(cx.theme().radius_lg)
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary.opacity(0.25))
                        .child(
                            div()
                                .w_full()
                                .px_3()
                                .py_2()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().muted_foreground)
                                .child(t(keys::EDITOR_EMPTY_RECENT_HEADING)),
                        )
                        .child(v_flex().p_1p5().gap_0p5().children(
                            recents.into_iter().enumerate().map(|(ix, path)| {
                                self.render_empty_recent_project_row(ix, path, cx)
                            }),
                        )),
                )
            })
            .child(self.render_empty_sandbox_cta(cx))
            .into_any_element()
    }

    fn render_center_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.show_editor && self.show_diagnostics {
            return self.render_diagnostics_panel(cx).into_any_element();
        }
        let studio = cx.entity().clone();
        v_resizable("polyglot-center-split")
            .on_resize(move |state: &Entity<ResizableState>, window, cx| {
                let Some(diag_px) = state.read(cx).sizes().get(1).copied() else {
                    return;
                };
                let h = f32::from(diag_px);
                studio.update(cx, |s, cx| {
                    if s.show_diagnostics && h >= 110.0 {
                        s.diagnostics_height = h.clamp(110.0, 460.0);
                        s.schedule_session_save(window, cx);
                    }
                });
            })
            .child(
                resizable_panel()
                    .visible(self.show_editor)
                    .child(self.render_center_editor(cx)),
            )
            .child(
                resizable_panel()
                    .visible(self.show_diagnostics)
                    .size(px(self.diagnostics_height))
                    .size_range(px(110.)..px(460.))
                    .child(self.render_diagnostics_panel(cx)),
            )
            .into_any_element()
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
            t(keys::AI_CHAT_QUICK_PROMPT_4),
            t(keys::AI_CHAT_QUICK_PROMPT_5),
        ];

        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(
                h_flex()
                    .h(px(PANEL_HEADER_HEIGHT_PX))
                    .px_2p5()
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
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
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
                            .child(with_tooltip(
                                "ai-open-keys-tip",
                                t(keys::TOOLTIP_AI_OPEN_KEYS),
                                Button::new("ai-open-keys-btn")
                                    .accessibility_id("ai.open-keys")
                                    .accessibility_label(t(keys::TOOLTIP_AI_OPEN_KEYS))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::KeyRound)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_settings_dialog(2, window, cx);
                                    })),
                            ))
                            .child(with_tooltip(
                                "ai-refresh-models-tip",
                                t(keys::TOOLTIP_AI_REFRESH_MODELS),
                                Button::new("ai-refresh-models-btn")
                                    .accessibility_id("ai.refresh-models")
                                    .accessibility_label(t(keys::TOOLTIP_AI_REFRESH_MODELS))
                                    .xsmall()
                                    .ghost()
                                    .disabled(!has_project)
                                    .icon(IconName::RefreshCw)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.refresh_ai_models(window, cx);
                                    })),
                            ))
                            .when(has_project && !is_empty_conversation, |row| {
                                row.child(with_tooltip(
                                    "clear-ai-chat-tip",
                                    t(keys::TOOLTIP_AI_CLEAR_CHAT),
                                    Button::new("clear-ai-chat-btn")
                                        .accessibility_id("ai.clear-chat")
                                        .xsmall()
                                        .ghost()
                                        .label(t(keys::AI_CHAT_CLEAR_BTN))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_chat(window, cx);
                                        })),
                                ))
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
            .child(self.render_ai_chat_list_body(
                has_project,
                show_no_keys,
                is_empty_conversation && self.ai_has_models && !is_streaming,
                session.entries.len(),
                quick_prompts,
                active_project_format,
                cx,
            ))
            .when(
                has_project
                    && (session.streaming
                        || !session.session_usage.is_empty()
                        || !session.session_duration.is_zero()),
                |panel| {
                    panel.child(Self::render_ai_usage_bar(
                        session.session_usage,
                        session.live_session_duration(),
                        cx,
                    ))
                },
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
                            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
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
                        with_tooltip(
                            "chat-stop-tip",
                            t(keys::TOOLTIP_AI_CHAT_STOP),
                            Button::new("chat-stop-btn")
                                .accessibility_id("ai.chat-stop")
                                .accessibility_label(t(keys::TOOLTIP_AI_CHAT_STOP))
                                .with_size(ComponentSize::Size(px(24.)))
                                .danger()
                                .rounded(circle_radius)
                                .w(send_btn_size)
                                .h(send_btn_size)
                                .icon(IconName::Square)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.stop_active_ai_turn(window, cx);
                                })),
                        )
                        .into_any_element()
                    } else {
                        with_tooltip(
                            "chat-send-tip",
                            t(keys::TOOLTIP_AI_CHAT_SEND),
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
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_chat_input(window, cx);
                                })),
                        )
                        .into_any_element()
                    })
            })
    }

    fn render_ai_chat_no_project(cx: &App) -> AnyElement {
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
    }

    fn render_ai_chat_no_keys(&self, cx: &mut Context<Self>) -> AnyElement {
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
                    .child(with_tooltip(
                        "no-keys-configure-tip",
                        t(keys::TOOLTIP_AI_CONFIGURE_KEYS),
                        Button::new("no-keys-configure-btn")
                            .accessibility_id("ai.no-keys.configure")
                            .xsmall()
                            .primary()
                            .icon(IconName::KeyRound)
                            .label(t(keys::AI_CHAT_CONFIGURE_KEYS_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings_dialog(2, window, cx);
                            })),
                    ))
                    .child(with_tooltip(
                        "no-keys-refresh-tip",
                        t(keys::TOOLTIP_AI_REFRESH_MODELS),
                        Button::new("no-keys-refresh-btn")
                            .accessibility_id("ai.no-keys.refresh")
                            .xsmall()
                            .outline()
                            .icon(IconName::RefreshCw)
                            .label(t(keys::AI_CHAT_REFRESH_MODELS_BTN))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh_ai_models(window, cx);
                            })),
                    )),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_ai_chat_list_body(
        &self,
        has_project: bool,
        show_no_keys: bool,
        show_quick_prompts: bool,
        entry_count: usize,
        quick_prompts: [String; 5],
        active_project_format: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !has_project {
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("ai-chat-scroll")
                        .size_full()
                        .p_3()
                        .child(Self::render_ai_chat_no_project(cx)),
                )
                .into_any_element();
        }
        if show_no_keys {
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("ai-chat-scroll")
                        .size_full()
                        .p_3()
                        .child(self.render_ai_chat_no_keys(cx)),
                )
                .into_any_element();
        }

        let total_items = entry_count + usize::from(show_quick_prompts);
        let current = self.ai_chat_list_state.item_count();
        if current != total_items {
            self.ai_chat_list_state.splice(0..current, total_items);
        }

        let view = cx.entity().clone();
        let quick_prompts = Arc::new(quick_prompts);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("ai-chat-scroll")
                    .accessibility_id("ai.chat.list")
                    .relative()
                    .size_full()
                    .child(
                        list(self.ai_chat_list_state.clone(), move |ix, _window, cx| {
                            let quick_prompts = Arc::clone(&quick_prompts);
                            let active_project_format = active_project_format.clone();
                            view.update(cx, |this, cx| {
                                this.render_virtual_ai_chat_row(
                                    ix,
                                    entry_count,
                                    total_items,
                                    show_quick_prompts,
                                    &quick_prompts,
                                    active_project_format.as_deref(),
                                    cx,
                                )
                            })
                        })
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.ai_chat_list_state),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_virtual_ai_chat_row(
        &self,
        ix: usize,
        entry_count: usize,
        total_items: usize,
        show_quick_prompts: bool,
        quick_prompts: &[String; 5],
        active_project_format: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_first = ix == 0;
        let is_last = ix + 1 == total_items;
        let inner = if let Some(entry) = self.ai_session.entries.get(ix).cloned() {
            self.render_chat_entry(ix, &entry, active_project_format, cx)
        } else if show_quick_prompts && ix == entry_count {
            self.render_ai_quick_prompts(quick_prompts.clone(), cx)
                .into_any_element()
        } else {
            div().into_any_element()
        };
        div()
            .w_full()
            .px_3()
            .when(is_first, |el| el.pt_3())
            .pb(if is_last { px(12.) } else { px(8.) })
            .child(inner)
            .into_any_element()
    }

    fn render_chat_entry(
        &self,
        ix: usize,
        entry: &ChatEntry,
        active_project_format: Option<&str>,
        cx: &App,
    ) -> AnyElement {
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
                        .when_some(active_project_format.map(str::to_owned), |hdr, fmt| {
                            hdr.child(Tag::secondary().small().outline().child(fmt))
                        }),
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
                usage,
                duration,
                ..
            } => {
                let effective_duration = if *streaming {
                    self.ai_session.live_turn_elapsed()
                } else {
                    *duration
                };
                Self::render_assistant_chat_entry(
                    ix,
                    provider_label,
                    content,
                    *streaming,
                    *usage,
                    effective_duration,
                    cx,
                )
            }
            ChatEntry::ToolCall {
                name,
                summary,
                status,
                detail,
                ..
            } => {
                Self::render_tool_call_chat_entry(ix, name, summary, *status, detail.as_deref(), cx)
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
    }

    fn render_ai_usage_bar(usage: TokenUsage, session_duration: Duration, cx: &App) -> AnyElement {
        let duration_str = format_turn_duration(session_duration);
        let summary_text = if !usage.is_empty() {
            tf(
                keys::AI_CHAT_USAGE_SUMMARY,
                &[
                    ("input", format_compact_tokens(usage.input_tokens).into()),
                    ("output", format_compact_tokens(usage.output_tokens).into()),
                    ("total", format_compact_tokens(usage.total_tokens()).into()),
                ],
            )
        } else {
            String::new()
        };
        let tooltip_text = format_usage_tooltip(usage, Some(session_duration), true);
        let a11y_label = if !summary_text.is_empty() {
            summary_text.clone()
        } else {
            duration_str.clone()
        };

        h_flex()
            .id("ai-token-usage-bar")
            .test_support()
            .accessibility_id("ai.token-usage")
            .aria_label(a11y_label)
            .tooltip(text_tooltip(tooltip_text))
            .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
            .px_2p5()
            .py_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.25))
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().truncate().child(summary_text))
            .when(!session_duration.is_zero(), |row| {
                row.child(div().flex_shrink_0().child(duration_str))
            })
            .into_any_element()
    }

    fn render_assistant_chat_entry(
        ix: usize,
        provider_label: &str,
        content: &str,
        streaming: bool,
        usage: Option<TokenUsage>,
        duration: Option<Duration>,
        cx: &App,
    ) -> AnyElement {
        let turn_badge = (!streaming)
            .then(|| format_turn_usage_badge(usage, duration))
            .flatten();

        v_flex()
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
                                    .child(provider_label.to_string()),
                            ),
                    )
                    .when(streaming, |hdr| {
                        let status_label = match duration {
                            Some(d) => format!(
                                "{} · {}",
                                t(keys::AI_CHAT_STREAMING_STATUS),
                                format_turn_duration(d)
                            ),
                            None => t(keys::AI_CHAT_STREAMING_STATUS),
                        };
                        hdr.child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(Spinner::new().xsmall().color(cx.theme().primary))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(status_label),
                                ),
                        )
                    })
                    .when_some(turn_badge, |hdr, (badge_text, tooltip_text)| {
                        hdr.child(
                            div()
                                .id(("chat-asst-usage", ix))
                                .test_support()
                                .accessibility_id(format!("ai.message.{ix}.usage"))
                                .aria_label(badge_text.clone())
                                .tooltip(text_tooltip(tooltip_text))
                                .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(badge_text),
                        )
                    }),
            )
            .child(if streaming {
                div()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(content.to_string())
                    .into_any_element()
            } else {
                div()
                    .text_xs()
                    .child(TextView::markdown(
                        ("chat-asst-md", ix),
                        content.to_string(),
                    ))
                    .into_any_element()
            })
            .into_any_element()
    }

    fn render_tool_call_chat_entry(
        ix: usize,
        name: &str,
        summary: &str,
        status: ToolCallStatus,
        detail: Option<&str>,
        cx: &App,
    ) -> AnyElement {
        let status_elem = match status {
            ToolCallStatus::Preparing | ToolCallStatus::Running => Spinner::new()
                .xsmall()
                .color(cx.theme().primary)
                .into_any_element(),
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
            ToolCallStatus::Error => cx.theme().danger.opacity(0.4),
            ToolCallStatus::Preparing | ToolCallStatus::Running => cx.theme().primary.opacity(0.35),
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
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(summary.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(name.to_string()),
                    ),
            )
            .when_some(detail.map(str::to_owned), |card, d| {
                card.child(
                    div()
                        .text_xs()
                        .text_color(if status == ToolCallStatus::Error {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(d),
                )
            })
            .into_any_element()
    }

    fn render_ai_quick_prompts(
        &self,
        quick_prompts: [String; 5],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .pt_1()
            .gap_1p5()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::AI_CHAT_QUICK_PROMPTS_LABEL)),
            )
            .children(quick_prompts.into_iter().enumerate().map(|(ix, prompt)| {
                let prompt_owned = prompt.clone();
                with_tooltip(
                    ("chat-quick-prompt-tip", ix),
                    t(keys::TOOLTIP_AI_QUICK_PROMPT),
                    Button::new(("chat-quick-prompt", ix))
                        .accessibility_id(format!("ai.quick-prompt.{ix}"))
                        .xsmall()
                        .outline()
                        .label(prompt)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_ai_turn(prompt_owned.clone(), window, cx);
                        })),
                )
            }))
    }

    fn handle_main_split_resize(
        &mut self,
        left: Option<f32>,
        history: Option<f32>,
        right: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        if self.show_sidebar
            && let Some(w) = left
            && w >= 170.0
        {
            self.left_sidebar_width = w.clamp(170.0, 420.0);
            changed = true;
        }
        if self.show_history
            && let Some(w) = history
            && w >= 260.0
        {
            self.history_panel_width = w.clamp(260.0, 520.0);
            changed = true;
        }
        if self.show_ai_chat
            && let Some(w) = right
            && w >= 260.0
        {
            self.ai_panel_width = w.clamp(260.0, 560.0);
            changed = true;
        }
        if changed {
            self.schedule_session_save(window, cx);
        }
    }
}

impl Drop for PolyglotStudio {
    fn drop(&mut self) {
        self.flush_pending_source_save();
    }
}

impl Focusable for PolyglotStudio {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PolyglotStudio {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.database_missing {
            return self.render_database_missing_screen(cx);
        }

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
            .on_action(cx.listener(|this, _: &ImportProject, window, cx| {
                this.open_import_wizard(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSandbox, window, cx| {
                this.open_or_download_sandbox(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseProjectTab, window, cx| {
                if let Some(ix) = this.model.active_project_ix {
                    this.close_project_tab(ix, window, cx);
                } else {
                    this.close_current_window(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.close_current_window(window, cx);
            }))
            .on_action(cx.listener(|this, _: &BuildProject, window, cx| {
                this.build_all_targets(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowProject, window, cx| {
                this.show_active_project_summary(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewSourceFile, window, cx| {
                this.open_project_action_modal(ProjectActionKind::NewSourceFile, window, cx);
            }))
            .on_action(cx.listener(|this, _: &AddLanguage, window, cx| {
                this.open_project_action_modal(ProjectActionKind::AddLanguage, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewGlossary, window, cx| {
                this.open_new_glossary(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ImportGlossary, _, cx| {
                this.prompt_import_glossary(cx);
            }))
            .on_action(cx.listener(|this, _: &EnforceProtectedTerms, window, cx| {
                this.open_project_action_modal(
                    ProjectActionKind::EnforceProtectedTerms,
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &SyncMissingKeys, window, cx| {
                this.open_project_action_modal(ProjectActionKind::SyncMissingKeys, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RemoveStaleKeys, window, cx| {
                this.open_project_action_modal(ProjectActionKind::RemoveStaleKeys, window, cx);
            }))
            .on_action(cx.listener(|this, _: &AddTarget, window, cx| {
                this.open_project_action_modal(ProjectActionKind::AddTarget, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenAbout, window, cx| {
                this.open_about_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.on_open_settings_click(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.focus_toolbar_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
                this.toggle_command_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDiagnosticsPanel, _, cx| {
                this.set_diagnostics_visible(!this.show_diagnostics, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.set_sidebar_visible(!this.show_sidebar, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleEditor, _, cx| {
                this.set_editor_visible(!this.show_editor, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleHistoryPanel, _, cx| {
                this.set_history_visible(!this.show_history, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleAiChatPanel, _, cx| {
                this.set_ai_chat_visible(!this.show_ai_chat, cx);
            }))
            .on_action(cx.listener(|this, _: &NextProjectTab, window, cx| {
                this.select_adjacent_project_tab(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PrevProjectTab, window, cx| {
                this.select_adjacent_project_tab(-1, window, cx);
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
            .child(if self.all_panels_hidden() {
                TitleBar::new().w_full().into_any_element()
            } else {
                self.render_toolbar(cx).into_any_element()
            })
            .child(if self.all_panels_hidden() {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_launch_view(cx))
            } else {
                let studio_resize = cx.entity().clone();
                let show_center = self.show_editor || self.show_diagnostics;
                div().flex_1().min_h_0().child(
                    h_resizable("polyglot-main-split")
                        .on_resize(move |state: &Entity<ResizableState>, window, cx| {
                            let sizes = state.read(cx).sizes().clone();
                            let left = sizes.first().copied().map(f32::from);
                            let history = sizes.get(2).copied().map(f32::from);
                            let right = sizes.get(3).copied().map(f32::from);
                            studio_resize.update(cx, |s, cx| {
                                s.handle_main_split_resize(left, history, right, window, cx);
                            });
                        })
                        .child(
                            resizable_panel()
                                .visible(self.show_sidebar)
                                .size(px(self.left_sidebar_width))
                                .size_range(px(170.)..px(420.))
                                .child(self.render_left_sidebar(cx)),
                        )
                        .child(
                            resizable_panel()
                                .visible(show_center)
                                .child(self.render_center_pane(cx)),
                        )
                        .child(
                            resizable_panel()
                                .visible(self.show_history)
                                .size(px(self.history_panel_width))
                                .size_range(px(260.)..px(520.))
                                .child(self.history_panel.clone()),
                        )
                        .child(
                            resizable_panel()
                                .visible(self.show_ai_chat)
                                .size(px(self.ai_panel_width))
                                .size_range(px(260.)..px(560.))
                                .child(self.render_ai_chat_panel(cx)),
                        ),
                )
            })
            .when(
                self.toolbar_search_open && !self.all_panels_hidden(),
                |root| {
                    root.child(deferred(self.render_toolbar_search_dropdown(cx)).with_priority(9))
                },
            )
            .when(self.command_palette_open, |root| {
                root.child(
                    deferred(self.command_palette.clone().into_any_element()).with_priority(10),
                )
            })
            .when(self.project_action_modal_open, |root| {
                root.child(
                    deferred(self.project_action_modal.clone().into_any_element())
                        .with_priority(10),
                )
            })
            .when(self.message_preview_modal_open, |root| {
                root.child(
                    deferred(self.message_preview_modal.clone().into_any_element())
                        .with_priority(10),
                )
            })
            .when(self.import_wizard_open, |root| {
                root.child(
                    deferred(self.import_wizard.clone().into_any_element()).with_priority(10),
                )
            })
            .when(self.glossary_wizard_open, |root| {
                root.child(
                    deferred(self.glossary_wizard.clone().into_any_element()).with_priority(10),
                )
            })
            .into_any_element()
    }
}

fn build_project_tab_context_menu(
    view: Entity<PolyglotStudio>,
    ix: usize,
    has_other_tabs: bool,
    menu: PopupMenu,
) -> PopupMenu {
    let v_close = view.clone();
    let v_close_others = view.clone();
    let v_close_all = view;
    menu.item(
        PopupMenuItem::new(t(keys::TAB_CONTEXT_CLOSE)).on_click(move |_, window, cx| {
            v_close.update(cx, |s, cx| s.close_project_tab(ix, window, cx));
        }),
    )
    .item(
        PopupMenuItem::new(t(keys::TAB_CONTEXT_CLOSE_OTHERS))
            .disabled(!has_other_tabs)
            .on_click(move |_, window, cx| {
                v_close_others.update(cx, |s, cx| s.close_other_project_tabs(ix, window, cx));
            }),
    )
    .item(
        PopupMenuItem::new(t(keys::TAB_CONTEXT_CLOSE_ALL)).on_click(move |_, window, cx| {
            v_close_all.update(cx, |s, cx| s.close_all_project_tabs(window, cx));
        }),
    )
}

fn build_tree_context_menu(
    view: Entity<PolyglotStudio>,
    item_id: &str,
    menu: PopupMenu,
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

    match kind {
        TreeNodeKind::WorkspaceRoot { workspace_ix } => {
            build_workspace_context_menu(view, workspace_ix, menu, window, cx)
        }
        TreeNodeKind::GlossariesRoot { project_ix } => {
            let v_new = view.clone();
            let v_imp = view.clone();
            menu.item(PopupMenuItem::new(t(keys::GLOSSARY_NEW_BTN)).on_click(
                move |_, window, cx| {
                    v_new.update(cx, |s, cx| s.open_glossary_wizard(project_ix, window, cx));
                },
            ))
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_IMPORT_BTN)).on_click(move |_, _, cx| {
                    v_imp.update(cx, |s, cx| s.prompt_import_glossary(cx));
                }),
            )
        }
        TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix } => {
            let v_new = view.clone();
            let v_imp = view.clone();
            menu.item(PopupMenuItem::new(t(keys::GLOSSARY_NEW_BTN)).on_click(
                move |_, window, cx| {
                    v_new.update(cx, |s, cx| {
                        if let Some(proj_ix) = s.first_project_ix_in_workspace(workspace_ix) {
                            s.open_glossary_wizard_with_scope(
                                proj_ix,
                                GlossaryScope::Workspace,
                                window,
                                cx,
                            );
                        }
                    });
                },
            ))
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_IMPORT_BTN)).on_click(move |_, _, cx| {
                    v_imp.update(cx, |s, cx| s.prompt_import_glossary(cx));
                }),
            )
        }
        TreeNodeKind::WorkspaceGlossaryItem {
            workspace_ix,
            glossary_id,
        } => {
            let v_open = view.clone();
            let v_imp = view.clone();
            let v_exp = view.clone();
            let v_del = view.clone();
            let id_open = glossary_id.clone();
            let id_exp = glossary_id.clone();
            let id_del = glossary_id;
            menu.item(
                PopupMenuItem::new("Open Glossary").on_click(move |_, _, cx| {
                    v_open.update(cx, |s, cx| {
                        s.open_workspace_glossary_document(workspace_ix, &id_open, cx)
                    });
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_IMPORT_BTN)).on_click(move |_, _, cx| {
                    v_imp.update(cx, |s, cx| s.prompt_import_glossary(cx));
                }),
            )
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_EXPORT_BTN)).on_click(move |_, _, cx| {
                    v_exp.update(cx, |s, cx| {
                        s.prompt_export_glossary_by_id(id_exp.clone(), cx)
                    });
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_DELETE_BTN))
                    .icon(IconName::Trash)
                    .danger()
                    .on_click(move |_, window, cx| {
                        v_del.update(cx, |s, cx| {
                            s.confirm_delete_glossary(id_del.clone(), window, cx)
                        });
                    }),
            )
        }
        TreeNodeKind::GlossaryItem {
            project_ix,
            glossary_id,
        } => {
            let v_open = view.clone();
            let v_new = view.clone();
            let v_imp = view.clone();
            let v_exp = view.clone();
            let v_del = view.clone();
            let id_open = glossary_id.clone();
            let id_exp = glossary_id.clone();
            let id_del = glossary_id;
            menu.item(
                PopupMenuItem::new("Open Glossary").on_click(move |_, _, cx| {
                    v_open.update(cx, |s, cx| {
                        s.open_glossary_document(project_ix, &id_open, cx)
                    });
                }),
            )
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_NEW_BTN)).on_click(move |_, window, cx| {
                    v_new.update(cx, |s, cx| s.open_glossary_wizard(project_ix, window, cx));
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_IMPORT_BTN)).on_click(move |_, _, cx| {
                    v_imp.update(cx, |s, cx| s.prompt_import_glossary(cx));
                }),
            )
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_EXPORT_BTN)).on_click(move |_, _, cx| {
                    v_exp.update(cx, |s, cx| {
                        s.prompt_export_glossary_by_id(id_exp.clone(), cx)
                    });
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t(keys::GLOSSARY_DELETE_BTN))
                    .icon(IconName::Trash)
                    .danger()
                    .on_click(move |_, window, cx| {
                        v_del.update(cx, |s, cx| {
                            s.confirm_delete_glossary(id_del.clone(), window, cx)
                        });
                    }),
            )
        }
        TreeNodeKind::ProjectRoot { project_ix } | TreeNodeKind::OutputRoot { project_ix } => {
            append_standard_project_menu_items(
                menu,
                &view,
                project_ix,
                ProjectMenuContext::Project,
                window,
                cx,
            )
        }
        TreeNodeKind::LocaleFolder { project_ix, locale } => append_standard_project_menu_items(
            menu,
            &view,
            project_ix,
            ProjectMenuContext::LocaleFolder { locale },
            window,
            cx,
        ),
        TreeNodeKind::SourceFile {
            project_ix,
            locale,
            path,
        } => append_standard_project_menu_items(
            menu,
            &view,
            project_ix,
            ProjectMenuContext::SourceFile { locale, path },
            window,
            cx,
        ),
        TreeNodeKind::OutputGroup {
            project_ix,
            group,
            target_ids,
        } => append_standard_project_menu_items(
            menu,
            &view,
            project_ix,
            ProjectMenuContext::Target {
                display_name: group,
                target_ids,
            },
            window,
            cx,
        ),
        TreeNodeKind::OutputFile {
            project_ix,
            target_ix,
            ..
        } => {
            let item_ctx = view
                .read(cx)
                .model
                .projects
                .get(project_ix)
                .and_then(|p| p.report.as_ref())
                .and_then(|r| r.targets.get(target_ix))
                .map(|t| ProjectMenuContext::Target {
                    display_name: target_format_label(t.format),
                    target_ids: vec![t.target_id.clone()],
                })
                .unwrap_or(ProjectMenuContext::Project);
            append_standard_project_menu_items(menu, &view, project_ix, item_ctx, window, cx)
        }
    }
}

enum ProjectMenuContext {
    Project,
    LocaleFolder {
        locale: String,
    },
    SourceFile {
        locale: String,
        path: PathBuf,
    },
    Target {
        display_name: String,
        target_ids: Vec<String>,
    },
}

fn build_workspace_context_menu(
    view: Entity<PolyglotStudio>,
    workspace_ix: usize,
    mut menu: PopupMenu,
    _window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (ws_has_config_error, has_editable_project) = {
        let studio = view.read(cx);
        let ws_err = studio
            .model
            .workspaces
            .get(workspace_ix)
            .is_some_and(|w| w.config_error.is_some());
        let editable = !ws_err
            && studio
                .model
                .workspace_member_project_indices(workspace_ix)
                .into_iter()
                .any(|proj_ix| {
                    studio.model.projects.get(proj_ix).is_some_and(|p| {
                        p.is_configured && !studio.is_project_ai_running(&p.config_path)
                    })
                });
        (ws_err, editable)
    };

    if has_editable_project {
        let view_lang = view.clone();
        menu = menu
            .item(
                PopupMenuItem::new(t(keys::TREE_CTX_ADD_LANGUAGE))
                    .icon(IconName::Languages)
                    .on_click(move |_, window, cx| {
                        view_lang.update(cx, |studio, cx| {
                            studio.open_add_language_modal_for_workspace(workspace_ix, window, cx);
                        });
                    }),
            )
            .separator();
    }

    if !ws_has_config_error {
        let view_overview = view.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::TREE_CTX_OPEN_WORKSPACE_OVERVIEW))
                .icon(IconName::Boxes)
                .on_click(move |_, window, cx| {
                    view_overview.update(cx, |studio, cx| {
                        studio.open_workspace_overview(workspace_ix, window, cx);
                    });
                }),
        );
    }

    let view_cfg = view.clone();
    let cfg_mode = ws_has_config_error.then_some(ConfigEditorMode::Toml);
    menu = menu.item(
        PopupMenuItem::new(t(keys::TREE_CTX_OPEN_CONFIG))
            .icon(IconName::FileCog)
            .on_click(move |_, window, cx| {
                view_cfg.update(cx, |studio, cx| {
                    studio.open_workspace_config_editor(workspace_ix, cfg_mode, window, cx);
                });
            }),
    );

    let view_info = view.clone();
    let view_close = view;
    menu.item(
        PopupMenuItem::new(t(keys::TREE_CTX_WORKSPACE_INFO))
            .icon(IconName::Info)
            .on_click(move |_, window, cx| {
                view_info.update(cx, |studio, cx| {
                    studio.open_workspace_info_dialog(workspace_ix, window, cx);
                });
            }),
    )
    .separator()
    .item(
        PopupMenuItem::new(t(keys::TREE_CTX_CLOSE_WORKSPACE))
            .icon(IconName::X)
            .on_click(move |_, window, cx| {
                view_close.update(cx, |studio, cx| {
                    studio.close_workspace(workspace_ix, window, cx);
                });
            }),
    )
}

fn append_standard_project_menu_items(
    mut menu: PopupMenu,
    view: &Entity<PolyglotStudio>,
    project_ix: usize,
    item_ctx: ProjectMenuContext,
    _window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (is_configured, locked, source_locale) = {
        let studio = view.read(cx);
        match studio.model.projects.get(project_ix) {
            Some(proj) => (
                proj.is_configured && !proj.is_missing && proj.config_error.is_none(),
                proj.is_missing
                    || proj.config_error.is_some()
                    || studio.is_project_ai_running(&proj.config_path),
                (!proj.config.project.source_locale.is_empty())
                    .then(|| proj.config.project.source_locale.clone()),
            ),
            None => (false, false, None),
        }
    };
    let explicit_locale = match &item_ctx {
        ProjectMenuContext::Project | ProjectMenuContext::Target { .. } => None,
        ProjectMenuContext::LocaleFolder { locale }
        | ProjectMenuContext::SourceFile { locale, .. } => Some(locale.clone()),
    };
    let target_locale = explicit_locale.or_else(|| source_locale.clone());

    // 1. Item actions: New File, plus context-specific actions (Delete Target, Delete Language,
    //    or Rename & Delete for source files).
    let new_file_disabled = !is_configured || locked || target_locale.is_none();
    let view_new_file = view.clone();
    let new_file_locale = target_locale;
    menu = menu.item(
        PopupMenuItem::new(t(keys::TREE_CTX_NEW_FILE))
            .icon(IconName::FilePlus)
            .disabled(new_file_disabled)
            .on_click(move |_, window, cx| {
                if let Some(locale) = new_file_locale.clone() {
                    view_new_file.update(cx, |studio, cx| {
                        studio.open_new_file_dialog(project_ix, locale, window, cx);
                    });
                }
            }),
    );

    match item_ctx {
        ProjectMenuContext::Project => {}
        ProjectMenuContext::Target {
            display_name,
            target_ids,
        } => {
            let view_remove = view.clone();
            let disabled = locked || target_ids.is_empty();
            menu = menu.item(
                PopupMenuItem::new(t(keys::TREE_CTX_REMOVE_TARGET))
                    .icon(IconName::Trash)
                    .danger()
                    .disabled(disabled)
                    .on_click(move |_, window, cx| {
                        let display_name = display_name.clone();
                        let target_ids = target_ids.clone();
                        view_remove.update(cx, |studio, cx| {
                            studio.open_remove_target_dialog(
                                project_ix,
                                display_name,
                                target_ids,
                                window,
                                cx,
                            );
                        });
                    }),
            );
        }
        ProjectMenuContext::LocaleFolder { locale } => {
            let is_source_locale = source_locale
                .as_deref()
                .is_some_and(|src| src.eq_ignore_ascii_case(&locale));
            if !is_source_locale {
                let view_delete = view.clone();
                menu = menu.item(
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
        }
        ProjectMenuContext::SourceFile { locale, path } => {
            let view_rename = view.clone();
            let view_delete = view.clone();
            let locale_rename = locale.clone();
            let path_rename = path.clone();
            menu = menu
                .item(
                    PopupMenuItem::new(t(keys::TREE_CTX_RENAME))
                        .icon(IconName::Pencil)
                        .disabled(locked)
                        .on_click(move |_, window, cx| {
                            let locale = locale_rename.clone();
                            let path = path_rename.clone();
                            view_rename.update(cx, |studio, cx| {
                                studio
                                    .open_rename_file_dialog(project_ix, locale, path, window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(t(keys::TREE_CTX_DELETE))
                        .icon(IconName::Trash)
                        .danger()
                        .disabled(locked)
                        .on_click(move |_, window, cx| {
                            let locale = locale.clone();
                            let path = path.clone();
                            view_delete.update(cx, |studio, cx| {
                                studio
                                    .open_delete_file_dialog(project_ix, locale, path, window, cx);
                            });
                        }),
                );
        }
    }

    menu = menu.separator();

    // 2. Project structure actions: Add Language, Add Target
    if is_configured && !locked {
        let view_lang = view.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::TREE_CTX_ADD_LANGUAGE))
                .icon(IconName::Languages)
                .on_click(move |_, window, cx| {
                    view_lang.update(cx, |studio, cx| {
                        studio.open_project_action_modal_for_project(
                            ProjectActionKind::AddLanguage,
                            project_ix,
                            window,
                            cx,
                        );
                    });
                }),
        );
    }

    if !locked {
        let view_target = view.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::TREE_CTX_ADD_TARGET))
                .icon(IconName::Target)
                .on_click(move |_, window, cx| {
                    view_target.update(cx, |studio, cx| {
                        studio.open_project_action_modal_for_project(
                            ProjectActionKind::AddTarget,
                            project_ix,
                            window,
                            cx,
                        );
                    });
                }),
        );
    }

    menu = menu.separator();

    // 2. Navigation & build actions: Open Overview, Open Configuration, Build Project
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
    let view_info = view.clone();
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
        PopupMenuItem::new(t(keys::TREE_CTX_PROJECT_INFO))
            .icon(IconName::Info)
            .on_click(move |_, window, cx| {
                view_info.update(cx, |studio, cx| {
                    studio.open_project_info_dialog(project_ix, window, cx);
                });
            }),
    )
    .item(
        PopupMenuItem::new(t(keys::TREE_CTX_BUILD_PROJECT))
            .icon(IconName::RefreshCw)
            .disabled(!is_configured || locked)
            .on_click(move |_, window, cx| {
                view_build.update(cx, |studio, cx| {
                    studio.build_projects_with_notification(vec![project_ix], window, cx);
                });
            }),
    )
    .separator()
    // 3. Project lifecycle: Close Project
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

fn project_used_locales(proj: &crate::workspace_model::LoadedProject) -> HashSet<String> {
    let mut set: HashSet<String> = proj
        .draft
        .project
        .locales
        .iter()
        .map(|l| l.to_ascii_lowercase())
        .collect();
    if let Some(src) = &proj.draft.project.source_locale {
        set.insert(src.to_ascii_lowercase());
    }
    set
}

fn format_diagnostic_location(
    file: &Path,
    project_root: Option<&Path>,
    line: Option<usize>,
    column: Option<usize>,
) -> SharedString {
    let rel = project_root
        .and_then(|root| file.strip_prefix(root).ok())
        .unwrap_or(file);
    let mut loc = rel.display().to_string();
    if let Some(line) = line {
        loc.push_str(&format!(":{line}"));
        if let Some(col) = column {
            loc.push_str(&format!(":{col}"));
        }
    }
    SharedString::from(loc)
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

fn parse_hex_color(hex: &str) -> Hsla {
    let trimmed = hex.trim_start_matches('#');
    if trimmed.len() >= 6
        && let Ok(val) = u32::from_str_radix(&trimmed[..6], 16)
    {
        return rgb(val).into();
    }
    rgb(0x888888).into()
}

fn forward_watched_event(
    res: notify::Result<Event>,
    watched_dirs: &HashSet<PathBuf>,
    tx: &mpsc::UnboundedSender<PathBuf>,
) {
    let Ok(event) = res else {
        return;
    };
    if event.kind.is_access() {
        return;
    }
    for p in event.paths {
        let is_source_or_config = p
            .extension()
            .is_some_and(|e| e == "mf2" || e == "ftl" || e == "toml");
        let is_watched_glossary_json = p.extension().is_some_and(|e| e == "json")
            && p.parent().is_some_and(|dir| {
                watched_dirs.contains(dir)
                    || watched_dirs.contains(&canonical_path_best_effort(dir))
            });
        if is_source_or_config || is_watched_glossary_json || watched_dirs.contains(&p) {
            let _ = tx.send(p);
        }
    }
}

fn write_text_file_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp_name = format!(
        ".polyglot-edit-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp_path = parent.join(tmp_name);
    std::fs::write(&tmp_path, text)?;
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn run_workspace_glossary_sync_batch(
    db_path: Option<&Path>,
    targets: Vec<(PathBuf, PathBuf)>,
) -> Vec<(PathBuf, String)> {
    let Ok(mut store) = (match db_path {
        Some(path) => TranslationStore::open_at(path),
        None => TranslationStore::open_default(),
    }) else {
        return Vec::new();
    };
    let mut errs = Vec::new();
    for (ws_root, ws_dir) in targets {
        if let Ok(report) = store.sync_workspace_glossaries_from_disk(&ws_root, &ws_dir) {
            errs.extend(report.errors);
        }
    }
    errs
}

fn workspace_glossaries_dir(ws_root: &Path, ws_config_path: &Path) -> PathBuf {
    if let Ok(polyglot_lib::PolyglotManifest::Workspace(ws)) =
        polyglot_lib::PolyglotManifest::load(ws_config_path)
    {
        return ws_root.join(ws.config.workspace.effective_glossaries_dir());
    }
    ws_root.join(polyglot_lib::DEFAULT_GLOSSARIES_DIR)
}

fn canonical_path_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        return canonical_config_key(parent).join(name);
    }
    path.to_path_buf()
}

#[doc(hidden)]
pub fn db_watch_target_set(db_path: &Path) -> HashSet<PathBuf> {
    let mut targets = HashSet::new();
    targets.insert(db_path.to_path_buf());
    targets.insert(canonical_path_best_effort(db_path));
    if let Some(db_dir) = db_path.parent() {
        targets.insert(db_dir.to_path_buf());
        let canon_dir = canonical_path_best_effort(db_dir);
        targets.insert(canon_dir.clone());
        if let Some(file_name) = db_path.file_name() {
            targets.insert(canon_dir.join(file_name));
        }
        if let (Some(parent), Some(dir_name)) = (db_dir.parent(), db_dir.file_name()) {
            let parent_joined_dir = canonical_config_key(parent).join(dir_name);
            targets.insert(parent_joined_dir.clone());
            if let Some(file_name) = db_path.file_name() {
                targets.insert(parent_joined_dir.join(file_name));
            }
        }
    }
    targets
}

fn register_db_watch_paths(watcher: &mut RecommendedWatcher, db_path: &Path) {
    let mut watched = HashSet::new();
    if let Some(db_dir) = db_path.parent() {
        if let Some(parent) = db_dir.parent()
            && parent.exists()
            && watched.insert(parent.to_path_buf())
        {
            let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
        }
        if db_dir.exists() && watched.insert(db_dir.to_path_buf()) {
            let _ = watcher.watch(db_dir, RecursiveMode::NonRecursive);
        }
    }
    if db_path.exists() && watched.insert(db_path.to_path_buf()) {
        let _ = watcher.watch(db_path, RecursiveMode::NonRecursive);
    }
}

#[doc(hidden)]
pub fn forward_db_watched_event(
    res: notify::Result<Event>,
    watched_targets: &HashSet<PathBuf>,
    tx: &mpsc::UnboundedSender<()>,
) {
    let Ok(event) = res else {
        return;
    };
    if event.kind.is_access() {
        return;
    }
    let relevant = event.paths.iter().any(|p| {
        watched_targets.contains(p) || watched_targets.contains(&canonical_path_best_effort(p))
    });
    if relevant {
        let _ = tx.send(());
    }
}

fn record_tool_finished(
    session: &mut WindowAiSession,
    call_id: String,
    name: String,
    summary: String,
    ok: bool,
    detail: Option<String>,
    ui_effect: &Option<ToolUiEffect>,
) {
    let next_status = if ok {
        ToolCallStatus::Done
    } else {
        ToolCallStatus::Error
    };
    if let Some(ChatEntry::ToolCall {
        summary: s,
        status,
        detail: d,
        ..
    }) = session
        .entries
        .iter_mut()
        .rev()
        .find(|e| matches!(e, ChatEntry::ToolCall { call_id: id, .. } if id == &call_id))
    {
        *s = summary;
        *status = next_status;
        *d = detail;
    } else {
        session.entries.push(ChatEntry::ToolCall {
            call_id,
            name,
            summary,
            status: next_status,
            detail,
        });
    }
    match ui_effect {
        Some(ToolUiEffect::ProjectFilesChanged { .. }) => {
            session.dirty_uncompiled = true;
        }
        Some(ToolUiEffect::CompileFinished { .. }) => {
            session.dirty_uncompiled = false;
        }
        None => {}
    }
}

fn format_usage_details(usage: TokenUsage) -> Option<String> {
    let mut parts = Vec::new();
    if usage.cached_tokens > 0 {
        parts.push(tf(
            keys::AI_CHAT_USAGE_CACHED,
            &[("count", format_exact_tokens(usage.cached_tokens).into())],
        ));
    }
    if usage.reasoning_tokens > 0 {
        parts.push(tf(
            keys::AI_CHAT_USAGE_REASONING,
            &[("count", format_exact_tokens(usage.reasoning_tokens).into())],
        ));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn format_usage_tooltip(usage: TokenUsage, duration: Option<Duration>, is_session: bool) -> String {
    let dur_str = duration.map(format_turn_duration).unwrap_or_default();
    if usage.is_empty() {
        let key = if is_session {
            keys::TOOLTIP_AI_USAGE_DURATION_ONLY
        } else {
            keys::TOOLTIP_AI_USAGE_TURN_DURATION_ONLY
        };
        return tf(key, &[("duration", dur_str.into())]);
    }
    let input = format_exact_tokens(usage.input_tokens);
    let output = format_exact_tokens(usage.output_tokens);
    let total = format_exact_tokens(usage.total_tokens());
    if let Some(details) = format_usage_details(usage) {
        let key = if is_session {
            keys::TOOLTIP_AI_USAGE_SUMMARY_DETAILS
        } else {
            keys::TOOLTIP_AI_USAGE_TURN_DETAILS
        };
        tf(
            key,
            &[
                ("input", input.into()),
                ("output", output.into()),
                ("total", total.into()),
                ("details", details.into()),
                ("duration", dur_str.into()),
            ],
        )
    } else {
        let key = if is_session {
            keys::TOOLTIP_AI_USAGE_SUMMARY
        } else {
            keys::TOOLTIP_AI_USAGE_TURN
        };
        tf(
            key,
            &[
                ("input", input.into()),
                ("output", output.into()),
                ("total", total.into()),
                ("duration", dur_str.into()),
            ],
        )
    }
}

fn format_turn_usage_badge(
    usage: Option<TokenUsage>,
    duration: Option<Duration>,
) -> Option<(String, String)> {
    let usage_non_empty = usage.filter(|u| !u.is_empty());
    let badge = match (usage_non_empty, duration) {
        (Some(u), Some(d)) => tf(
            keys::AI_CHAT_USAGE_TURN_TOKENS_DURATION,
            &[
                ("total", format_compact_tokens(u.total_tokens()).into()),
                ("duration", format_turn_duration(d).into()),
            ],
        ),
        (Some(u), None) => tf(
            keys::AI_CHAT_USAGE_TURN_TOKENS_ONLY,
            &[("total", format_compact_tokens(u.total_tokens()).into())],
        ),
        (None, Some(d)) => format_turn_duration(d),
        (None, None) => return None,
    };
    let tooltip = format_usage_tooltip(usage_non_empty.unwrap_or_default(), duration, false);
    Some((badge, tooltip))
}

fn mark_running_tools_aborted(session: &mut WindowAiSession) {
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

fn tree_node_icon(kind: Option<&TreeNodeKind>, expanded: bool) -> IconName {
    match kind {
        Some(TreeNodeKind::WorkspaceRoot { .. }) => IconName::Boxes,
        Some(TreeNodeKind::ProjectRoot { .. }) => IconName::Languages,
        Some(
            TreeNodeKind::LocaleFolder { .. }
            | TreeNodeKind::GlossariesRoot { .. }
            | TreeNodeKind::WorkspaceGlossariesRoot { .. }
            | TreeNodeKind::OutputRoot { .. }
            | TreeNodeKind::OutputGroup { .. },
        ) => {
            if expanded {
                IconName::FolderOpen
            } else {
                IconName::Folder
            }
        }
        Some(TreeNodeKind::GlossaryItem { .. } | TreeNodeKind::WorkspaceGlossaryItem { .. }) => {
            IconName::Lock
        }
        Some(TreeNodeKind::SourceFile { .. } | TreeNodeKind::OutputFile { .. }) | None => {
            IconName::FileCode
        }
    }
}

fn project_tab_label(proj: &crate::workspace_model::LoadedProject) -> String {
    proj.config.project.name.clone()
}

fn collect_watcher_batch(
    first_path: PathBuf,
    rx: &mut mpsc::UnboundedReceiver<PathBuf>,
) -> Vec<PathBuf> {
    let mut batch = vec![first_path];
    while let Ok(p) = rx.try_recv() {
        if !batch.contains(&p) {
            batch.push(p);
        }
    }
    batch
}

fn seed_new_target_locales(
    project_root: &Path,
    draft: &polyglot_lib::PolyglotConfigDraft,
    prev_locales: &HashSet<String>,
) -> Vec<String> {
    let mut newly_added = Vec::new();
    let Ok(validated_cfg) = draft.try_into_config() else {
        return newly_added;
    };
    for loc in &validated_cfg.project.locales {
        if prev_locales.contains(&loc.to_ascii_lowercase())
            || loc.eq_ignore_ascii_case(&validated_cfg.project.source_locale)
        {
            continue;
        }
        newly_added.push(loc.clone());
        if let Err(err) = seed_target_locale_from_source(project_root, &validated_cfg, loc) {
            warn!(
                error = %err,
                locale = %loc,
                "failed to seed target locale files from source"
            );
        }
    }
    newly_added
}

type BatchCompileResult = (
    PathBuf,
    anyhow::Result<(polyglot_lib::PolyglotConfig, polyglot_lib::BuildReport)>,
);

fn compile_projects_batch(
    rt: &tokio::runtime::Runtime,
    targets: Vec<(PathBuf, PathBuf)>,
) -> Vec<BatchCompileResult> {
    rt.block_on(async move {
        let futs = targets.into_iter().map(|(key, config_path)| async move {
            let res = compile_and_write_async(config_path, true).await;
            (key, res)
        });
        futures::future::join_all(futs).await
    })
}

fn format_language_notification_label(tag: &str) -> String {
    SUPPORTED_LOCALES
        .iter()
        .find(|loc| loc.tag.eq_ignore_ascii_case(tag))
        .map(|loc| format!("{} ({})", loc.english_name, loc.tag))
        .unwrap_or_else(|| tag.to_string())
}

#[doc(hidden)]
pub fn format_compile_duration(elapsed: Duration) -> String {
    let ms = elapsed.as_millis();
    if ms < 1_000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", elapsed.as_secs_f64())
    }
}

#[doc(hidden)]
pub fn format_build_notification_summary(
    project_count: usize,
    error_count: usize,
    warning_count: usize,
    elapsed: Duration,
) -> String {
    let projects = tf(
        keys::NOTIFICATION_BUILD_PROJECTS,
        &[("count", project_count.into())],
    );
    let errors = tf(
        keys::DIAGNOSTICS_ERROR_COUNT,
        &[("count", error_count.into())],
    );
    let warnings = tf(keys::STATUS_WARNINGS, &[("count", warning_count.into())]);
    let duration = format_compile_duration(elapsed);
    tf(
        keys::NOTIFICATION_BUILD_SUMMARY,
        &[
            ("projects", projects.as_str().into()),
            ("errors", errors.as_str().into()),
            ("warnings", warnings.as_str().into()),
            ("duration", duration.as_str().into()),
        ],
    )
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInfoSnapshot {
    pub name: String,
    pub source_format: String,
    pub source_language: String,
    pub target_languages: Vec<String>,
    pub output_formats: Vec<String>,
    pub path: String,
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceInfoSnapshot {
    pub name: String,
    pub path: String,
    pub projects: Vec<ProjectInfoSnapshot>,
}

fn format_locale_info_label(tag: &str) -> String {
    let trimmed = tag.trim();
    if let Some(supported) = polyglot_lib::locales::find_supported_locale(trimmed) {
        format!("{} ({})", supported.english_name, supported.tag)
    } else {
        trimmed.to_string()
    }
}

fn build_project_info_snapshot(
    proj: &crate::workspace_model::LoadedProject,
) -> ProjectInfoSnapshot {
    let name = if !proj.draft.project.name.trim().is_empty() {
        proj.draft.project.name.trim().to_string()
    } else {
        proj.config.project.name.clone()
    };

    let source_format = proj
        .draft
        .project
        .source_format
        .or_else(|| {
            proj.is_configured
                .then_some(proj.config.project.source_format)
        })
        .map(source_format_label)
        .unwrap_or_else(|| t(keys::DIALOG_INFO_NOT_CONFIGURED));

    let source_tag = proj
        .draft
        .project
        .source_locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let cfg_src = proj.config.project.source_locale.trim();
            (!cfg_src.is_empty()).then_some(cfg_src)
        });

    let source_language = source_tag
        .map(format_locale_info_label)
        .unwrap_or_else(|| t(keys::DIALOG_INFO_NOT_CONFIGURED));

    let mut seen_targets = HashSet::new();
    let mut target_languages = Vec::new();
    for locale in &proj.draft.project.locales {
        let trimmed = locale.trim();
        if trimmed.is_empty() {
            continue;
        }
        if source_tag.is_some_and(|src| src.eq_ignore_ascii_case(trimmed)) {
            continue;
        }
        if seen_targets.insert(trimmed.to_ascii_lowercase()) {
            target_languages.push(format_locale_info_label(trimmed));
        }
    }

    let mut seen_formats = HashSet::new();
    let mut output_formats = Vec::new();
    for target in &proj.draft.targets {
        let label = target_format_label(target.format);
        if seen_formats.insert(label.clone()) {
            output_formats.push(label);
        }
    }

    ProjectInfoSnapshot {
        name,
        source_format,
        source_language,
        target_languages,
        output_formats,
        path: proj.root_dir.display().to_string(),
    }
}

#[doc(hidden)]
pub fn build_workspace_info_snapshot(
    model: &WorkspaceModel,
    workspace_ix: usize,
) -> Option<WorkspaceInfoSnapshot> {
    let ws = model.workspaces.get(workspace_ix)?;
    let projects = model
        .workspace_member_project_indices(workspace_ix)
        .into_iter()
        .filter_map(|ix| model.projects.get(ix))
        .map(build_project_info_snapshot)
        .collect();

    Some(WorkspaceInfoSnapshot {
        name: ws.name.clone(),
        path: ws.root_dir.display().to_string(),
        projects,
    })
}

fn render_info_row(label: String, value: String, mono: bool, cx: &App) -> impl IntoElement {
    let mut val_el = div()
        .flex_1()
        .min_w_0()
        .text_xs()
        .text_color(cx.theme().foreground)
        .child(value);
    if mono {
        val_el = val_el.font_family(cx.theme().mono_font_family.clone());
    }
    h_flex()
        .w_full()
        .items_start()
        .gap_3()
        .child(
            div()
                .w(px(136.))
                .flex_shrink_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(val_el)
}

fn render_project_info_section(
    info: &ProjectInfoSnapshot,
    show_heading: bool,
    cx: &App,
) -> impl IntoElement {
    let target_langs_text = if info.target_languages.is_empty() {
        t(keys::DIALOG_INFO_NONE)
    } else {
        info.target_languages.join(", ")
    };
    let output_formats_text = if info.output_formats.is_empty() {
        t(keys::DIALOG_INFO_NONE)
    } else {
        info.output_formats.join(", ")
    };

    let mut section = v_flex().w_full().gap_2();
    if show_heading {
        section = section.child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(info.name.clone()),
        );
    }

    section
        .child(render_info_row(
            t(keys::DIALOG_INFO_SOURCE_FORMAT),
            info.source_format.clone(),
            false,
            cx,
        ))
        .child(render_info_row(
            t(keys::DIALOG_INFO_SOURCE_LANGUAGE),
            info.source_language.clone(),
            false,
            cx,
        ))
        .child(render_info_row(
            t(keys::DIALOG_INFO_TARGET_LANGUAGES),
            target_langs_text,
            false,
            cx,
        ))
        .child(render_info_row(
            t(keys::DIALOG_INFO_OUTPUT_FORMATS),
            output_formats_text,
            false,
            cx,
        ))
        .child(render_info_row(
            t(keys::DIALOG_INFO_PATH),
            info.path.clone(),
            true,
            cx,
        ))
}

struct FormatFilesBatchOutcome {
    formatted_files: HashSet<PathBuf>,
    skipped_count: usize,
}

fn format_projects_batch(
    targets: Vec<(PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Result<FormatFilesBatchOutcome, String> {
    let mut outcome = FormatFilesBatchOutcome {
        formatted_files: HashSet::new(),
        skipped_count: 0,
    };
    for (root_dir, config) in targets {
        let report =
            polyglot_lib::format_project_files(&root_dir, &config).map_err(|e| e.to_string())?;
        outcome.formatted_files.extend(report.formatted_files);
        outcome.skipped_count += report.skipped_files.len();
    }
    Ok(outcome)
}

fn collect_extra_key_samples<'a>(
    summaries: impl IntoIterator<Item = &'a polyglot_lib::ProjectStatusSummary>,
    limit: usize,
) -> Vec<String> {
    let mut samples = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for summary in summaries {
        for extra in &summary.extra_items {
            if seen.insert(extra.key.as_str()) {
                samples.push(extra.key.clone());
                if samples.len() >= limit {
                    return samples;
                }
            }
        }
    }
    samples
}

struct RemoveStaleKeysBatchOutcome {
    deleted_keys: usize,
    affected_locales: HashSet<String>,
    written_files: HashSet<PathBuf>,
    modified_project_keys: Vec<PathBuf>,
    updated_statuses: Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)>,
}

fn remove_stale_keys_batch(
    targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Result<RemoveStaleKeysBatchOutcome, String> {
    let mut store = TranslationStore::open_default().map_err(|e| e.to_string())?;
    let mut outcome = RemoveStaleKeysBatchOutcome {
        deleted_keys: 0,
        affected_locales: HashSet::new(),
        written_files: HashSet::new(),
        modified_project_keys: Vec::new(),
        updated_statuses: Vec::with_capacity(targets.len()),
    };

    for (key, root_dir, config) in targets {
        let report = store
            .remove_stale_keys(&root_dir, &config)
            .map_err(|e| e.to_string())?;
        if report.deleted_keys > 0 {
            outcome.deleted_keys += report.deleted_keys;
            outcome.affected_locales.extend(report.affected_locales);
            outcome.written_files.extend(report.written_files);
            outcome.modified_project_keys.push(key.clone());
        }
        let protected = store
            .protected_term_matcher_for_project(&root_dir)
            .unwrap_or_default();
        if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
            let status = polyglot_lib::compute_project_status_with_protected(&catalog, &protected);
            outcome.updated_statuses.push((key, status));
        }
    }

    Ok(outcome)
}

struct SyncKeysBatchOutcome {
    added_keys: usize,
    deleted_keys: usize,
    affected_locales: HashSet<String>,
    written_files: HashSet<PathBuf>,
    modified_project_keys: Vec<PathBuf>,
    updated_statuses: Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)>,
}

fn sync_missing_keys_batch(
    targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Result<SyncKeysBatchOutcome, String> {
    let mut store = TranslationStore::open_default().map_err(|e| e.to_string())?;
    let mut outcome = SyncKeysBatchOutcome {
        added_keys: 0,
        deleted_keys: 0,
        affected_locales: HashSet::new(),
        written_files: HashSet::new(),
        modified_project_keys: Vec::new(),
        updated_statuses: Vec::with_capacity(targets.len()),
    };

    for (key, root_dir, config) in targets {
        let report = store
            .sync_target_keys(&root_dir, &config)
            .map_err(|e| e.to_string())?;
        if report.added_keys > 0 || report.deleted_keys > 0 {
            outcome.added_keys += report.added_keys;
            outcome.deleted_keys += report.deleted_keys;
            outcome.affected_locales.extend(report.affected_locales);
            outcome.written_files.extend(report.written_files);
            outcome.modified_project_keys.push(key.clone());
        }
        let protected = store
            .protected_term_matcher_for_project(&root_dir)
            .unwrap_or_default();
        if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
            let status = polyglot_lib::compute_project_status_with_protected(&catalog, &protected);
            outcome.updated_statuses.push((key, status));
        }
    }

    Ok(outcome)
}

struct EnforceProtectedBatchOutcome {
    reverted_translations: usize,
    affected_messages: usize,
    affected_locales: HashSet<String>,
    written_files: HashSet<PathBuf>,
    modified_project_keys: Vec<PathBuf>,
    updated_statuses: Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)>,
}

fn enforce_protected_terms_batch(
    targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Result<EnforceProtectedBatchOutcome, String> {
    let mut store = TranslationStore::open_default().map_err(|e| e.to_string())?;
    let mut outcome = EnforceProtectedBatchOutcome {
        reverted_translations: 0,
        affected_messages: 0,
        affected_locales: HashSet::new(),
        written_files: HashSet::new(),
        modified_project_keys: Vec::new(),
        updated_statuses: Vec::with_capacity(targets.len()),
    };

    for (key, root_dir, config) in targets {
        let report = store
            .enforce_protected_terms(&root_dir, &config)
            .map_err(|e| e.to_string())?;
        if report.reverted_translations > 0 {
            outcome.reverted_translations += report.reverted_translations;
            outcome.affected_messages += report.affected_messages;
            outcome.affected_locales.extend(report.affected_locales);
            outcome.written_files.extend(report.written_files);
            outcome.modified_project_keys.push(key.clone());
        }
        let protected = store
            .protected_term_matcher_for_project(&root_dir)
            .unwrap_or_default();
        if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
            let status = polyglot_lib::compute_project_status_with_protected(&catalog, &protected);
            outcome.updated_statuses.push((key, status));
        }
    }

    Ok(outcome)
}

fn recompute_statuses_with_protected(
    db_path: Option<&Path>,
    targets: Vec<(PathBuf, PathBuf, polyglot_lib::PolyglotConfig)>,
) -> Vec<(PathBuf, polyglot_lib::ProjectStatusSummary)> {
    let store = match db_path {
        Some(path) => TranslationStore::open_at(path).ok(),
        None => TranslationStore::open_default().ok(),
    };
    let mut out = Vec::with_capacity(targets.len());
    for (key, root_dir, config) in targets {
        let protected = store
            .as_ref()
            .and_then(|s| s.protected_term_matcher_for_project(&root_dir).ok())
            .unwrap_or_default();
        if let Ok(catalog) = polyglot_lib::load_catalog(&root_dir, &config) {
            let status = polyglot_lib::compute_project_status_with_protected(&catalog, &protected);
            out.push((key, status));
        }
    }
    out
}

fn run_toolbar_fts_search(query: &str, targets: &[(usize, String, PathBuf)]) -> Vec<FlatSearchRow> {
    let Ok(store) = TranslationStore::open_default() else {
        return Vec::new();
    };
    let mut all_hits = Vec::new();
    let mut seen_glossary_refs: HashSet<String> = HashSet::new();
    for (project_ix, project_name, root_dir) in targets {
        let Ok(Some(proj)) = store.get_project_by_root(root_dir) else {
            continue;
        };
        if let Ok(hits) = store.search_project(proj.id, query, None, None, 40) {
            for hit in hits {
                if hit.doc_type == SearchDocType::GlossaryTerm
                    && !seen_glossary_refs.insert(hit.source_ref.clone())
                {
                    continue;
                }
                all_hits.push(ScopedSearchHit {
                    project_ix: *project_ix,
                    project_name: project_name.clone(),
                    hit,
                });
            }
        }
    }
    all_hits.sort_by(|a, b| {
        a.hit
            .rank
            .partial_cmp(&b.hit.rank)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.hit.entry_key.cmp(&b.hit.entry_key))
    });
    all_hits.truncate(60);
    group_search_hits(all_hits)
}

fn search_doc_type_color(doc_type: SearchDocType, cx: &App) -> Hsla {
    match doc_type {
        SearchDocType::Message | SearchDocType::Attribute => cx.theme().primary,
        SearchDocType::Term => cx.theme().info,
        SearchDocType::Comment | SearchDocType::ResourceComment => cx.theme().muted_foreground,
        SearchDocType::Annotation => cx.theme().warning,
        SearchDocType::GlossaryTerm => cx.theme().warning,
    }
}

fn search_doc_type_badge_label(doc_type: SearchDocType) -> Option<String> {
    match doc_type {
        SearchDocType::Message | SearchDocType::Attribute => None,
        SearchDocType::Term => Some(t(keys::TOOLBAR_SEARCH_TYPE_TERM)),
        SearchDocType::Comment => Some(t(keys::TOOLBAR_SEARCH_TYPE_COMMENT)),
        SearchDocType::ResourceComment => Some(t(keys::TOOLBAR_SEARCH_TYPE_RESOURCE_COMMENT)),
        SearchDocType::Annotation => Some(t(keys::TOOLBAR_SEARCH_TYPE_ANNOTATION)),
        SearchDocType::GlossaryTerm => Some(t(keys::TOOLBAR_SEARCH_TYPE_GLOSSARY)),
    }
}

/// Number of history items fetched per lazy-loaded page.
const HISTORY_PAGE_SIZE: usize = 50;

/// Maximum number of recently visited scopes cached in memory for instant language/tab switching.
const HISTORY_CACHE_CAPACITY: usize = 8;

/// Short debounce (ms) coalescing rapid tree/tab switches before spawning a SQLite/Automerge read.
const HISTORY_SWITCH_DEBOUNCE_MS: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryRefreshReason {
    Navigation,
    ExplicitControl,
    DataChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum HistoryLocaleKey {
    Workspace(PathBuf),
    Project(PathBuf),
}

#[derive(Clone)]
enum HistoryPaginationCursor {
    Locale(polyglot_lib::HistoryPageCursor),
    Glossary(polyglot_lib::HistoryPageCursor),
    Workspace(HashMap<PathBuf, Option<polyglot_lib::HistoryPageCursor>>),
}

#[derive(Clone)]
struct HistoryPageResult {
    snapshot: HistorySnapshot,
    next_cursor: Option<HistoryPaginationCursor>,
    has_more: bool,
}

#[derive(Clone)]
struct CachedHistoryPage {
    scope: crate::history_panel::HistoryScope,
    edited_only: bool,
    page: HistoryPageResult,
}

enum HistoryRefreshRequest {
    Empty,
    Glossary {
        glossary_id: String,
    },
    Workspace {
        workspace_root: PathBuf,
        workspace_name: String,
        locale: String,
        available_locales: Vec<String>,
        members: Vec<(PathBuf, String)>,
    },
    Locale {
        project_root: PathBuf,
        project_name: String,
        locale: String,
        available_locales: Vec<String>,
        is_source: bool,
    },
}

impl HistoryRefreshRequest {
    fn target_scope(&self) -> Option<crate::history_panel::HistoryScope> {
        match self {
            Self::Empty => None,
            Self::Glossary { glossary_id } => Some(crate::history_panel::HistoryScope::Glossary {
                glossary_id: glossary_id.clone(),
                glossary_name: glossary_id.clone(),
            }),
            Self::Workspace {
                workspace_root,
                workspace_name,
                locale,
                available_locales,
                ..
            } => Some(crate::history_panel::HistoryScope::Workspace {
                workspace_root: workspace_root.clone(),
                workspace_name: workspace_name.clone(),
                locale: locale.clone(),
                available_locales: available_locales.clone(),
            }),
            Self::Locale {
                project_root,
                project_name,
                locale,
                available_locales,
                is_source,
            } => Some(crate::history_panel::HistoryScope::Locale {
                project_root: project_root.clone(),
                project_name: project_name.clone(),
                locale: locale.clone(),
                available_locales: available_locales.clone(),
                is_source: *is_source,
            }),
        }
    }
}

#[derive(Clone)]
enum HistorySnapshot {
    Empty,
    Glossary {
        glossary_id: String,
        glossary_name: String,
        items: Vec<polyglot_lib::GlossaryHistoryItem>,
    },
    Workspace {
        workspace_root: PathBuf,
        workspace_name: String,
        locale: String,
        available_locales: Vec<String>,
        items: Vec<crate::history_panel::WorkspaceHistoryItem>,
    },
    Locale {
        project_root: PathBuf,
        project_name: String,
        locale: String,
        available_locales: Vec<String>,
        is_source: bool,
        items: Vec<polyglot_lib::LocaleHistoryItem>,
    },
}

impl HistorySnapshot {
    fn scope(&self) -> Option<crate::history_panel::HistoryScope> {
        match self {
            Self::Empty => None,
            Self::Glossary {
                glossary_id,
                glossary_name,
                ..
            } => Some(crate::history_panel::HistoryScope::Glossary {
                glossary_id: glossary_id.clone(),
                glossary_name: glossary_name.clone(),
            }),
            Self::Workspace {
                workspace_root,
                workspace_name,
                locale,
                available_locales,
                ..
            } => Some(crate::history_panel::HistoryScope::Workspace {
                workspace_root: workspace_root.clone(),
                workspace_name: workspace_name.clone(),
                locale: locale.clone(),
                available_locales: available_locales.clone(),
            }),
            Self::Locale {
                project_root,
                project_name,
                locale,
                available_locales,
                is_source,
                ..
            } => Some(crate::history_panel::HistoryScope::Locale {
                project_root: project_root.clone(),
                project_name: project_name.clone(),
                locale: locale.clone(),
                available_locales: available_locales.clone(),
                is_source: *is_source,
            }),
        }
    }
}

fn open_store_for_path(
    db_path: Option<&Path>,
) -> std::result::Result<TranslationStore, polyglot_lib::PolyglotError> {
    match db_path {
        Some(path) => TranslationStore::open_at(path),
        None => TranslationStore::open_default(),
    }
}

fn empty_history_page(req: HistoryRefreshRequest) -> HistoryPageResult {
    let snapshot = match req {
        HistoryRefreshRequest::Empty => HistorySnapshot::Empty,
        HistoryRefreshRequest::Glossary { glossary_id } => HistorySnapshot::Glossary {
            glossary_name: glossary_id.clone(),
            glossary_id,
            items: Vec::new(),
        },
        HistoryRefreshRequest::Workspace {
            workspace_root,
            workspace_name,
            locale,
            available_locales,
            ..
        } => HistorySnapshot::Workspace {
            workspace_root,
            workspace_name,
            locale,
            available_locales,
            items: Vec::new(),
        },
        HistoryRefreshRequest::Locale {
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
        } => HistorySnapshot::Locale {
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
            items: Vec::new(),
        },
    };
    HistoryPageResult {
        snapshot,
        next_cursor: None,
        has_more: false,
    }
}

fn load_history_page(
    db_path: Option<&Path>,
    req: HistoryRefreshRequest,
    cursor: Option<HistoryPaginationCursor>,
    page_size: usize,
    edited_only: bool,
) -> HistoryPageResult {
    if matches!(req, HistoryRefreshRequest::Empty) {
        return empty_history_page(req);
    }
    match open_store_for_path(db_path) {
        Ok(store) => load_history_page_from_store(&store, req, cursor, page_size, edited_only),
        Err(_) => empty_history_page(req),
    }
}

fn load_history_page_from_store(
    store: &TranslationStore,
    req: HistoryRefreshRequest,
    cursor: Option<HistoryPaginationCursor>,
    page_size: usize,
    edited_only: bool,
) -> HistoryPageResult {
    match req {
        HistoryRefreshRequest::Empty => empty_history_page(HistoryRefreshRequest::Empty),
        HistoryRefreshRequest::Glossary { glossary_id } => {
            let glossary_name = store
                .get_glossary(&glossary_id)
                .ok()
                .flatten()
                .map(|g| g.name)
                .unwrap_or_else(|| glossary_id.clone());
            let g_cursor = match cursor {
                Some(HistoryPaginationCursor::Glossary(c)) => Some(c),
                _ => None,
            };
            let page = store
                .list_glossary_history_page(&glossary_id, g_cursor, page_size, edited_only)
                .ok();
            let (items, next_cursor, has_more) = match page {
                Some(p) => (
                    p.items,
                    p.next_cursor.map(HistoryPaginationCursor::Glossary),
                    p.has_more,
                ),
                None => (Vec::new(), None, false),
            };
            HistoryPageResult {
                snapshot: HistorySnapshot::Glossary {
                    glossary_id,
                    glossary_name,
                    items,
                },
                next_cursor,
                has_more,
            }
        }
        HistoryRefreshRequest::Workspace {
            workspace_root,
            workspace_name,
            locale,
            available_locales,
            members,
        } => {
            let prev_map = match cursor {
                Some(HistoryPaginationCursor::Workspace(m)) => Some(m),
                _ => None,
            };
            let per_member_limit = (page_size / members.len().max(1)).max(15);
            let mut items = Vec::new();
            let mut next_map: HashMap<PathBuf, Option<polyglot_lib::HistoryPageCursor>> =
                HashMap::new();
            let mut any_more = false;
            for (project_root, project_name) in members {
                let member_cursor = match &prev_map {
                    Some(map) => match map.get(&project_root) {
                        Some(Some(c)) => Some(*c),
                        Some(None) => {
                            next_map.insert(project_root, None);
                            continue;
                        }
                        None => None,
                    },
                    None => None,
                };
                if let Ok(Some(rec)) = store.get_project_by_root(&project_root)
                    && let Ok(page) = store.list_locale_history_page(
                        rec.id,
                        &locale,
                        member_cursor,
                        per_member_limit,
                        edited_only,
                    )
                {
                    if page.has_more {
                        any_more = true;
                    }
                    next_map.insert(project_root.clone(), page.next_cursor);
                    items.extend(page.items.into_iter().map(|item| {
                        crate::history_panel::WorkspaceHistoryItem {
                            project_root: project_root.clone(),
                            project_name: project_name.clone(),
                            item,
                        }
                    }));
                } else {
                    next_map.insert(project_root, None);
                }
            }
            items.sort_by_key(|a| std::cmp::Reverse(a.item.created_at));
            HistoryPageResult {
                snapshot: HistorySnapshot::Workspace {
                    workspace_root,
                    workspace_name,
                    locale,
                    available_locales,
                    items,
                },
                next_cursor: any_more.then_some(HistoryPaginationCursor::Workspace(next_map)),
                has_more: any_more,
            }
        }
        HistoryRefreshRequest::Locale {
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
        } => {
            let loc_cursor = match cursor {
                Some(HistoryPaginationCursor::Locale(c)) => Some(c),
                _ => None,
            };
            let page = store
                .get_project_by_root(&project_root)
                .ok()
                .flatten()
                .and_then(|rec| {
                    store
                        .list_locale_history_page(
                            rec.id,
                            &locale,
                            loc_cursor,
                            page_size,
                            edited_only,
                        )
                        .ok()
                });
            let (items, next_cursor, has_more) = match page {
                Some(p) => (
                    p.items,
                    p.next_cursor.map(HistoryPaginationCursor::Locale),
                    p.has_more,
                ),
                None => (Vec::new(), None, false),
            };
            HistoryPageResult {
                snapshot: HistorySnapshot::Locale {
                    project_root,
                    project_name,
                    locale,
                    available_locales,
                    is_source,
                    items,
                },
                next_cursor,
                has_more,
            }
        }
    }
}
