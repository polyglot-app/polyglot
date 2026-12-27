mod ai_chat;
mod ai_panel;
mod archive;
mod context_menus;
mod diagnostics;
mod dialogs;
mod editor;
mod file_notes;
mod glossary;
mod history;
mod modals;
mod notes;
mod project_ops;
mod sandbox;
mod session;
mod settings_dialog;
mod sidebar;
mod toolbar;
mod toolbar_search;
mod watchers;

#[cfg(debug_assertions)]
pub use ai_chat::{AiChatEntryFixture, AiChatStateFixture, AiModelFixture, AiModelGroupFixture};
pub use dialogs::{ProjectInfoSnapshot, WorkspaceInfoSnapshot, build_workspace_info_snapshot};
pub use project_ops::{format_build_notification_summary, format_compile_duration};
pub use watchers::{db_watch_target_set, forward_db_watched_event};

use crate::ai::agent::{
    AgentEvent, TokenUsage, format_compact_tokens, format_exact_tokens, format_turn_duration,
};
use crate::ai::keystore::{
    KeySource, KeyStore, LocalProviderRegistry, build_genai_client_with_local,
};
use crate::ai::prompt::{
    AiPromptContext, ProjectContext, WorkspacePromptContext, build_auto_translate_project_prompt,
    build_auto_translate_workspace_prompt, system_prompt_for_scope_with_custom,
};
use crate::ai::prompts_store::{
    CustomSystemPrompt, QuickPromptItem, effective_quick_prompts, load_quick_prompts_from,
    load_system_prompt_from, quick_prompts_path, reset_prompt_file, save_prompt_markdown_to,
    system_prompt_path,
};
use crate::ai::providers::{
    ProviderInfo, ProviderModels, all_configurable_providers, detect_available_providers,
    is_featured_provider, load_model_catalog_with_local, probe_local_provider, process_env,
    provider_label_from_spec,
};
use crate::ai::tools::{NamedProjectHandle, ProjectHandle, ToolTarget, ToolUiEffect};
use crate::app_menu::{
    AddLanguage, AddTarget, BuildProject, ClearRecentProjects, CloseProjectTab, CloseWindow,
    EnforceProtectedTerms, ExportArchive, ExtensionMenuAction, FocusSearch, ImportArchive,
    ImportGlossary, ImportProject, MenuPanelVisibility, MinimizeWindow, NewGlossary, NewProject,
    NewSourceFile, NextProjectTab, OpenAbout, OpenProject, OpenRecentProject, OpenSandbox,
    OpenSettings, PrevProjectTab, RemoveStaleKeys, SaveFile, ShowProject, SyncMissingKeys,
    ToggleAiChatPanel, ToggleCommandPalette, ToggleDiagnosticsPanel, ToggleEditor,
    ToggleHistoryPanel, ToggleNotesPanel, ToggleSidebar, UpdateTranslations, ZoomWindow,
    abbreviate_home, set_app_menus_with_panels,
};
use crate::command_palette::{
    BUILD_PROJECT_SHORTCUT, COMMAND_PALETTE_SHORTCUT, CommandPaletteEvent, CommandPaletteView,
    FOCUS_SEARCH_SHORTCUT, OPEN_PROJECT_SHORTCUT, OPEN_SETTINGS_SHORTCUT, kbd_for_shortcut,
};
use crate::config_editor::{ConfigEditorEvent, ConfigEditorView, unique_target_id};
use crate::diagnostics_groups::{
    DiagnosticGroupKey, DiagnosticListRow, build_diagnostic_rows, format_locales_preview,
    grouped_diagnostic_counts,
};
use crate::extension::{
    ExtensionOverlaySlot, HostCommand, NotificationKind, SidebarRowContext, SidebarRowKind,
    StudioEvent, StudioHost,
};
use crate::glossary_view::{GlossaryScopeLocales, GlossaryView, GlossaryViewEvent};
use crate::glossary_wizard_modal::{GlossaryWizardEvent, GlossaryWizardModal};
use crate::highlighter::{PolyglotLanguage, polyglot_highlighter_factory};
use crate::history_diff_modal::{HistoryDiffModal, HistoryDiffModalEvent, HistoryDiffTarget};
use crate::history_panel::{HistoryPanelEvent, HistoryPanelView};
use crate::i18n::{keys, source_format_label, t, target_format_label, tf};
use crate::import_wizard_modal::{ImportWizardEvent, ImportWizardModal};
use crate::message_editor_panel::{
    MessageEditorPanel, MessageEditorPanelEvent, MessageTranslationPhase, UndoAiTranslation,
};
use crate::notes_panel::{NotesFilter, NotesPanelView};
use crate::project_action_modal::{
    ProjectActionKind, ProjectActionModal, ProjectActionModalEvent, ProjectOption,
    SourceFileTypeOption, new_source_file_type_options, render_file_type_dropdown,
    render_new_file_form_body, render_new_file_form_footer,
};
use crate::project_summary::{ProjectSummaryEvent, ProjectSummaryView, WorkspaceProjectSlice};
use crate::prompts_editor::{PromptsEditorEvent, PromptsEditorTab, PromptsEditorView};
use crate::sandbox::{
    SANDBOXES, SandboxProgress, SandboxSpec, default_sandbox, download_and_extract_sandbox_for,
    is_in_sandbox, probe_sandbox_size, sandbox_exists, sandbox_project_dir, sandbox_project_exists,
};
use crate::settings::{
    ConfigEditorMode, GuiSettings, LocalProviderConfig, LocalProviderKind, ThemePreference,
};
use crate::term_editor_panel::{TermEditorPanel, TermEditorPanelEvent};
use crate::themes::ThemePalette;
use crate::toolbar_search::{
    FlatSearchRow, ScopedSearchHit, first_selectable_index, format_search_snippet,
    group_search_hits, icon_for_doc_type, step_selectable_index,
};
use crate::ui_state::{
    DockLayoutState, EXTENSION_SIDE_PANEL_WIDTH_PX, OverlayEntry, OverlayId, OverlayStack,
    OverlayTier, PersistedUiState, ProjectTabUiState, SavedActiveDocument, SavedListOffset,
    SavedWindowBounds, ScreenMode, WindowScreen, WindowUiState, compute_window_key,
};
use crate::workspace_config_editor::{WorkspaceConfigEditorEvent, WorkspaceConfigEditorView};
use crate::workspace_model::{
    ActiveDocument, CompileStatus, OpenPathResult, TreeDescriptor, TreeNodeKind, WorkspaceModel,
    compile_and_write_async, compile_and_write_for_scope_async, create_empty_project,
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
    SearchableVec, Select, SelectDelegate, SelectEvent, SelectGroup, SelectItem, SelectState,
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
    AndroidPluralStyle, CompileScope, GlossaryExchangeFormat, GlossaryKind, GlossaryScope,
    GlossaryTermUpsert, PlainTextFormat, SUPPORTED_LOCALES, SearchDocType, Severity, SpanInfo,
    TargetConfig, TargetFormat, TranslationStore, seed_target_locale_from_source,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{error, info, warn};

use ai_chat::{
    AbortOnDrop, ChatEntry, ModelSelectDelegate, ToolCallStatus, WindowAiSession,
    format_turn_usage_badge, format_usage_tooltip,
};
use context_menus::{
    build_project_tab_context_menu, build_tree_context_menu, project_used_locales,
};
use history::{CachedHistoryPage, HistoryLocaleKey, HistoryPaginationCursor, HistoryRefreshReason};
use project_ops::collect_extra_key_samples;
use watchers::{DbSyncJob, DbSyncProgress};

const COMPILE_DEBOUNCE_MS: u64 = 250;

const SOURCE_SAVE_DEBOUNCE_MS: u64 = 300;

const AI_WATCH_GRACE_MS: u64 = 600;

const SESSION_SAVE_DEBOUNCE_MS: u64 = 300;

use crate::PanelTitleBar;
use gpui_kit::rems;

const APP_ICON_PNG: &[u8] = include_bytes!("../../../../icons/logo.png");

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
        Err(_) => {
            let cfg = if abs.is_file() {
                abs
            } else {
                abs.join("polyglot.toml")
            };
            if cfg.is_file() {
                vec![canonical_config_key(&cfg)]
            } else {
                Vec::new()
            }
        }
    }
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
    prompts_editor: Entity<PromptsEditorView>,
    editing_ai_prompts: bool,
    custom_system_prompt: CustomSystemPrompt,
    custom_quick_prompts: Option<Vec<QuickPromptItem>>,
    project_summary: Entity<ProjectSummaryView>,
    command_palette: Entity<CommandPaletteView>,
    project_action_modal: Entity<ProjectActionModal>,
    message_editor_panel: Entity<MessageEditorPanel>,
    message_editor_panel_open: bool,
    message_editor_translate_task: Option<Task<()>>,
    message_editor_translate_target: Option<(Option<usize>, String)>,
    message_editor_translate_lock_key: Option<PathBuf>,
    message_editor_translate_lock_guard: Option<crate::ProjectLockGuard>,
    message_editor_translate_watch_mute: Option<(PathBuf, Instant)>,
    pending_auto_translate_advance: Option<modals::PendingAutoTranslateAdvance>,
    import_wizard: Entity<ImportWizardModal>,
    glossary_view: Entity<GlossaryView>,
    term_editor_panel: Entity<TermEditorPanel>,
    term_editor_panel_open: bool,
    glossary_wizard: Entity<GlossaryWizardModal>,
    notes_panel: Entity<NotesPanelView>,
    show_notes: bool,
    notes_panel_width: f32,
    notes_filter: NotesFilter,
    notes_locale_override: Option<String>,
    notes_search_query: String,
    notes_refresh_gen: u64,
    notes_refresh_task: Option<Task<()>>,
    history_panel: Entity<HistoryPanelView>,
    history_diff_modal: Entity<HistoryDiffModal>,
    show_history: bool,
    history_panel_width: f32,
    history_selected_locales: HashMap<HistoryLocaleKey, Option<String>>,
    toolbar_search_input: Entity<InputState>,
    toolbar_search_focused: bool,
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
    saved_window_bounds: Option<SavedWindowBounds>,
    ui_state_path: Option<PathBuf>,
    persisted_window_key: Option<String>,
    pending_project_ui_restore: HashMap<PathBuf, ProjectTabUiState>,
    pending_output_restore: HashMap<PathBuf, (String, PathBuf)>,
    session_save_task: Option<Task<()>>,
    restoring_session: bool,
    #[cfg(debug_assertions)]
    persist_disabled: bool,
    chat_input: Entity<TextareaState>,
    ai_chat_list_state: ListState,
    ai_keystore: Arc<KeyStore>,
    local_ai_registry: LocalProviderRegistry,
    ai_client: genai::Client,
    ai_providers: Vec<ProviderInfo>,
    ai_transcript_logger: crate::ai::transcript::AiTranscriptLogger,
    quick_translate_session_id: String,
    ai_models_loading: bool,
    ai_has_models: bool,
    model_select: Entity<SelectState<ModelSelectDelegate>>,
    selected_model: Option<String>,
    ai_session: WindowAiSession,
    settings_active_tab: usize,
    settings_expanded_provider: Option<&'static str>,
    settings_show_all_providers: bool,
    settings_key_inputs: HashMap<&'static str, Entity<InputState>>,
    settings_provider_search: Option<Entity<InputState>>,
    settings_provider_search_sub: Option<Subscription>,
    settings_max_tool_rounds_input: Option<Entity<InputState>>,
    settings_max_tool_rounds_sub: Option<Subscription>,
    settings_transcript_retention_input: Option<Entity<InputState>>,
    settings_transcript_retention_sub: Option<Subscription>,
    settings_profile_username_input: Option<Entity<InputState>>,
    settings_profile_username_sub: Option<Subscription>,
    settings_profile_lang_select:
        Option<Entity<SelectState<SearchableVec<settings_dialog::ProfileLanguageOption>>>>,
    settings_profile_lang_sub: Option<Subscription>,
    settings_key_error: Option<String>,
    settings_expanded_local_provider: Option<LocalProviderKind>,
    settings_local_host_inputs: HashMap<LocalProviderKind, Entity<InputState>>,
    settings_local_port_inputs: HashMap<LocalProviderKind, Entity<InputState>>,
    settings_local_probe_status: HashMap<LocalProviderKind, settings_dialog::LocalProbeStatus>,
    settings_local_probe_tasks: HashMap<LocalProviderKind, Task<()>>,
    settings_local_error: Option<String>,
    learned_spellcheck_words: Arc<std::sync::RwLock<HashSet<String>>>,
    file_dialog_error: Option<String>,
    file_dialog_ext: &'static str,
    file_dialog_sub: Option<Subscription>,
    file_dialog_type_sub: Option<Subscription>,
    tokio_rt: Arc<tokio::runtime::Runtime>,
    compile_tasks: HashMap<PathBuf, Task<()>>,
    build_all_task: Option<Task<()>>,
    model_load_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
    _watcher: Option<RecommendedWatcher>,
    db_path: Option<PathBuf>,
    db_known_present: bool,
    screen: WindowScreen,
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
    history_filter: crate::history_panel::HistoryFilter,
    history_search_query: String,
    /// When set, pins the History sidebar to a single key in a specific project (either a
    /// message key when `is_document == false` or a document relative path when `is_document == true`).
    history_entry_key_filter: Option<(PathBuf, String, bool)>,
    history_cursor: Option<HistoryPaginationCursor>,
    history_page_cache: Vec<CachedHistoryPage>,
    sandbox_progress: SandboxProgress,
    sandbox_download_bytes: Option<u64>,
    sandbox_task: Option<Task<()>>,
    _sandbox_size_task: Option<Task<()>>,
    archive_progress: archive::ArchiveProgressState,
    archive_task: Option<Task<()>>,
    last_self_save: Option<(PathBuf, Instant)>,
    pending_source_save: Option<(PathBuf, String, usize)>,
    source_save_task: Option<Task<()>>,
    file_note_gutter_rows: std::rc::Rc<std::cell::RefCell<std::collections::BTreeSet<usize>>>,
    file_notes_mf2_index: std::rc::Rc<std::cell::RefCell<crate::editor_notes::Mf2LineIndex>>,
    file_notes_cards: Vec<crate::editor_notes::FileNoteCard>,
    file_notes_open: bool,
    editing_file_note: Option<crate::editor_notes::FileNoteTarget>,
    file_note_input: Option<Entity<TextareaState>>,
    context_menu_note_row: std::rc::Rc<std::cell::Cell<Option<usize>>>,
    window_id: u64,
    persist_empty_session: bool,
    extension_host: StudioHost,
    _extension_cmd_task: Option<Task<()>>,
    overlays: OverlayStack,
    _subscriptions: Vec<Subscription>,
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.screen.is_database_missing() {
            return self.render_database_missing_screen(cx);
        }

        // Recover focus if no dialog/sheet is active and nothing is focused at all. Without focus
        // inside `PolyglotStudio`, macOS greys out all menu items and key bindings stop working.
        if !window.has_active_dialog(cx)
            && !window.has_active_sheet(cx)
            && window.focused(cx).is_none()
        {
            Self::defer_restore_studio_focus(self.focus_handle.clone(), true, window, cx);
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
            .on_action(cx.listener(|this, _: &ExportArchive, window, cx| {
                this.on_export_archive_click(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ImportArchive, window, cx| {
                this.on_import_archive_click(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSandbox, window, cx| {
                this.open_or_download_sandbox(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SaveFile, window, cx| {
                if this.editing_file_note.is_some() {
                    this.save_editing_file_note(false, window, cx);
                    this.source_editor.update(cx, |ed, cx| ed.focus(window, cx));
                } else if this.message_editor_panel_open
                    && this.message_editor_panel.read(cx).is_editing()
                {
                    this.message_editor_panel.update(cx, |panel, cx| {
                        panel.save_editing(window, cx);
                    });
                } else {
                    this.save_active_source_file(window, cx);
                }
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
            .on_action(cx.listener(|this, _: &UpdateTranslations, window, cx| {
                this.open_project_action_modal(ProjectActionKind::UpdateTranslations, window, cx);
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
            .on_action(cx.listener(|this, _: &ToggleDiagnosticsPanel, window, cx| {
                this.set_diagnostics_visible(!this.show_diagnostics, cx);
                if !this.show_diagnostics {
                    this.focus_handle.focus(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.set_sidebar_visible(!this.show_sidebar, cx);
                if !this.show_sidebar {
                    this.focus_handle.focus(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleEditor, window, cx| {
                this.toggle_editor_panel(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleNotesPanel, window, cx| {
                this.set_notes_visible(!this.show_notes, cx);
                if !this.show_notes {
                    this.focus_handle.focus(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleHistoryPanel, window, cx| {
                this.set_history_visible(!this.show_history, cx);
                if !this.show_history {
                    this.focus_handle.focus(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleAiChatPanel, window, cx| {
                this.set_ai_chat_visible(!this.show_ai_chat, cx);
                if !this.show_ai_chat {
                    this.focus_handle.focus(window, cx);
                }
            }))
            .on_action(cx.listener(
                |this, _: &crate::editor_notes::EditEditorNote, window, cx| {
                    this.open_file_note_editor_for_context_row(window, cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::editor_notes::DeleteEditorNote, window, cx| {
                    this.delete_file_note_for_context_row(window, cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::editor_notes::OpenInMessageEditor, window, cx| {
                    this.open_message_editor_for_context_row(window, cx);
                },
            ))
            .on_action(cx.listener(|this, _: &NextProjectTab, window, cx| {
                this.select_adjacent_project_tab(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PrevProjectTab, window, cx| {
                this.select_adjacent_project_tab(-1, window, cx);
            }))
            .on_action(
                cx.listener(|this, action: &ExtensionMenuAction, window, cx| {
                    this.dispatch_extension_action(&action.action_id, window, cx);
                }),
            )
            .on_action(|_: &MinimizeWindow, window, _| {
                window.minimize_window();
            })
            .on_action(|_: &ZoomWindow, window, _| {
                window.zoom_window();
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && !window.has_active_dialog(cx)
                    && !window.has_active_sheet(cx)
                    && let Some(top_ext) = this.overlays.topmost_open_extension_id()
                {
                    this.close_overlay(&top_ext, window, cx);
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(if self.all_panels_hidden() {
                TitleBar::new().w_full().into_any_element()
            } else {
                self.render_toolbar(window, cx).into_any_element()
            })
            .child(if self.all_panels_hidden() {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_launch_view(window, cx))
            } else {
                let studio_resize = cx.entity().clone();
                let show_center = self.show_editor || self.show_diagnostics;
                div().flex_1().min_h_0().child(
                    h_resizable("polyglot-main-split")
                        .on_resize(move |state: &Entity<ResizableState>, window, cx| {
                            let sizes = state.read(cx).sizes().clone();
                            let left = sizes.first().copied().map(f32::from);
                            let notes = sizes.get(2).copied().map(f32::from);
                            let history = sizes.get(3).copied().map(f32::from);
                            let right = sizes.get(4).copied().map(f32::from);
                            studio_resize.update(cx, |s, cx| {
                                s.handle_main_split_resize(left, notes, history, right, window, cx);
                            });
                        })
                        .child(
                            resizable_panel()
                                .visible(self.show_sidebar)
                                .size(px(self.left_sidebar_width))
                                .size_range(px(170.)..px(420.))
                                .child(self.render_left_sidebar(window, cx)),
                        )
                        .child(
                            resizable_panel()
                                .visible(show_center)
                                .child(self.render_center_pane(window, cx)),
                        )
                        .child(
                            resizable_panel()
                                .visible(self.show_notes)
                                .size(px(self.notes_panel_width))
                                .size_range(px(260.)..px(520.))
                                .child(self.notes_panel.clone()),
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
            .children(self.render_overlay_layers(window, cx))
            .when_some(self.render_archive_progress_overlay(cx), |root, overlay| {
                root.child(
                    deferred(overlay).with_priority(OverlayTier::Progress.deferred_priority()),
                )
            })
            .into_any_element()
    }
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

fn canonical_path_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        return canonical_config_key(parent).join(name);
    }
    path.to_path_buf()
}

impl PolyglotStudio {
    /// Creates a studio window, loads saved settings and restores the previous session alongside `initial_paths`.
    pub fn new(initial_paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = GuiSettings::load();
        let persisted = PersistedUiState::load();
        let saved_window = persisted.primary_window().cloned();
        let initial_dock = saved_window
            .as_ref()
            .map(|w| w.dock.clone())
            .unwrap_or(persisted.default_layout);
        let mut studio = Self::build_studio(settings, initial_dock, false, window, cx);
        studio.init_default_database_watcher(window, cx);
        studio.refresh_ai_models(window, cx);
        studio.apply_ui_state(saved_window, initial_paths, window, cx);
        studio.probe_sandbox_download_size(window, cx);
        studio.sync_window_title_and_menus(window, cx);
        studio
    }

    /// Creates a fresh empty studio window (starting on the launch screen without restoring
    /// previous session tabs or overwriting the primary window's saved session if closed empty).
    pub fn new_empty_window(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = GuiSettings::load();
        let persisted = PersistedUiState::load();
        let mut studio = Self::build_studio(settings, persisted.default_layout, false, window, cx);
        studio.persist_empty_session = false;
        studio.screen = WindowScreen::Launch {
            tip_index: sandbox::next_launch_tip_index(),
        };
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
        studio.screen = WindowScreen::Launch {
            tip_index: sandbox::next_launch_tip_index(),
        };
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
        Self::new_isolated_with_layout(
            settings,
            DockLayoutState::default(),
            initial_paths,
            window,
            cx,
        )
    }

    /// Creates an isolated studio window using custom `settings` and `dock` layout for tests.
    #[cfg(debug_assertions)]
    pub fn new_isolated_with_layout(
        settings: GuiSettings,
        dock: DockLayoutState,
        initial_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut studio = Self::build_studio(settings, dock, true, window, cx);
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

    /// Configures an explicit `ui_state.json` path for deterministic persistence tests without
    /// touching the user's real data directory or `gui_settings.json`.
    #[cfg(debug_assertions)]
    pub fn set_ui_state_path_for_test(&mut self, path: Option<PathBuf>) {
        self.ui_state_path = path;
    }

    /// Captures a snapshot of the window's complete serializable [`WindowUiState`].
    #[cfg(debug_assertions)]
    pub fn capture_ui_state_snapshot(&mut self, cx: &mut Context<Self>) -> WindowUiState {
        self.capture_ui_state(cx)
    }

    /// Restores a previously captured [`WindowUiState`] snapshot (used by headless restart tests).
    #[cfg(debug_assertions)]
    pub fn apply_ui_state_for_test(
        &mut self,
        state: WindowUiState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_ui_state(Some(state), Vec::new(), window, cx);
    }

    /// Persists the current UI state immediately to the configured `ui_state_path` (for tests).
    #[cfg(debug_assertions)]
    pub fn persist_ui_state_now_for_test(&mut self, cx: &mut Context<Self>) {
        self.persist_session(cx);
    }

    /// Returns the currently applied dock layout state.
    pub fn dock_layout_state(&self) -> DockLayoutState {
        self.current_dock_layout()
    }

    /// Returns the number of currently open projects in this window.
    pub fn open_project_count(&self) -> usize {
        self.model.projects.len()
    }

    /// Returns the index of the currently active project tab, if any.
    pub fn active_project_index(&self) -> Option<usize> {
        self.model.active_project_ix
    }

    /// Returns whether the command palette modal is currently open.
    pub fn is_command_palette_open(&self) -> bool {
        self.overlays.is_open(&OverlayId::CommandPalette)
    }

    /// Returns whether the project action modal is currently open.
    pub fn is_project_action_modal_open(&self) -> bool {
        self.overlays.is_open(&OverlayId::ProjectActionModal)
    }

    /// Returns whether the project action modal is currently on its project selection step.
    pub fn is_project_action_modal_selecting_project(&self, cx: &App) -> bool {
        self.project_action_modal.read(cx).is_selecting_project()
    }

    /// Returns whether the message preview modal is currently open.
    pub fn is_message_editor_panel_open(&self) -> bool {
        self.message_editor_panel_open
    }

    /// Returns a handle to the message preview modal entity.
    pub fn message_editor_panel(&self) -> Entity<MessageEditorPanel> {
        self.message_editor_panel.clone()
    }

    /// Returns whether the docked Term editor split panel is currently open.
    pub fn is_term_editor_panel_open(&self) -> bool {
        self.term_editor_panel_open
    }

    /// Returns a handle to the docked Term editor panel entity.
    pub fn term_editor_panel(&self) -> Entity<TermEditorPanel> {
        self.term_editor_panel.clone()
    }

    /// Returns a handle to the glossary view entity.
    pub fn glossary_view(&self) -> Entity<GlossaryView> {
        self.glossary_view.clone()
    }

    /// Returns a handle to the project summary view entity.
    pub fn project_summary(&self) -> Entity<ProjectSummaryView> {
        self.project_summary.clone()
    }

    /// Returns whether the import wizard modal is currently open.
    pub fn is_import_wizard_open(&self) -> bool {
        self.overlays.is_open(&OverlayId::ImportWizard)
    }

    /// Returns a handle to the import wizard modal entity.
    pub fn import_wizard(&self) -> Entity<ImportWizardModal> {
        self.import_wizard.clone()
    }

    /// Returns the active top-level [`ScreenMode`] of this window.
    pub fn screen_mode(&self) -> ScreenMode {
        self.screen.mode()
    }

    /// Returns `true` when the database-missing recovery screen is active.
    pub fn is_database_missing(&self) -> bool {
        self.screen.is_database_missing()
    }

    /// Returns whether the left project tree sidebar is currently visible.
    pub fn is_sidebar_visible(&self) -> bool {
        self.screen.mode() == ScreenMode::Studio && self.show_sidebar
    }

    /// Returns whether the center editor pane is currently visible.
    pub fn is_editor_visible(&self) -> bool {
        self.screen.mode() == ScreenMode::Studio && self.show_editor
    }

    fn dock_all_panels_hidden(&self) -> bool {
        !self.show_sidebar
            && !self.show_editor
            && !self.show_diagnostics
            && !self.show_notes
            && !self.show_history
            && !self.show_ai_chat
    }

    /// Returns whether all workspace panels are currently hidden (showing the launch view).
    pub fn all_panels_hidden(&self) -> bool {
        self.screen.is_launch() || self.dock_all_panels_hidden()
    }

    /// Returns whether the launch screen (including its inline sandbox progress bar) is currently visible.
    pub fn is_launch_view_visible(&self) -> bool {
        if self.all_panels_hidden() {
            return true;
        }
        if !self.show_editor || self.editing_ai_prompts {
            return false;
        }
        !self.model.is_viewing_workspace_summary()
            && !self.model.is_viewing_project_summary()
            && !self.model.active_project().is_some_and(|p| p.is_missing)
            && !matches!(
                self.model
                    .active_project()
                    .and_then(|p| p.active_doc.as_ref()),
                Some(ActiveDocument::Glossary { .. })
            )
            && !self.model.is_viewing_output()
            && !self.is_active_config_file()
            && self.model.active_file().is_none()
    }

    /// Returns whether the diagnostics panel is currently visible.
    pub fn is_diagnostics_visible(&self) -> bool {
        self.screen.mode() == ScreenMode::Studio && self.show_diagnostics
    }

    /// Returns the currently open file path in the active project editor, if any.
    pub fn active_file(&self) -> Option<&Path> {
        self.model.active_file().map(PathBuf::as_path)
    }

    /// Returns the right-hand Notes browser sidebar entity.
    pub fn notes_panel(&self) -> Entity<NotesPanelView> {
        self.notes_panel.clone()
    }

    /// Returns whether the right-hand Notes browser panel is currently visible.
    pub fn is_notes_visible(&self) -> bool {
        self.screen.mode() == ScreenMode::Studio && self.show_notes
    }

    /// Returns the History & Time Travel sidebar entity.
    pub fn history_panel(&self) -> Entity<HistoryPanelView> {
        self.history_panel.clone()
    }

    /// Returns whether the History & Time Travel panel is currently visible.
    pub fn is_history_visible(&self) -> bool {
        self.screen.mode() == ScreenMode::Studio && self.show_history
    }

    /// Returns whether the AI assistant chat panel is currently visible.
    pub fn is_ai_chat_visible(&self) -> bool {
        self.screen.mode() == ScreenMode::Studio && self.show_ai_chat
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

    fn build_studio(
        settings: GuiSettings,
        initial_dock: DockLayoutState,
        #[cfg_attr(not(debug_assertions), allow(unused_variables))] persist_disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        settings.theme.apply(settings.palette, Some(window), cx);
        crate::themes::apply_base_font_size(settings.base_font_size, Some(window), cx);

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
        let file_note_gutter_rows =
            std::rc::Rc::new(std::cell::RefCell::new(std::collections::BTreeSet::new()));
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
        let learned_spellcheck_words: Arc<std::sync::RwLock<HashSet<String>>> =
            Arc::new(std::sync::RwLock::new(
                settings
                    .learned_spellcheck_words
                    .iter()
                    .map(|w| w.to_lowercase())
                    .collect(),
            ));
        let local_ai_registry: LocalProviderRegistry = Arc::new(std::sync::RwLock::new(
            settings.all_local_provider_configs(),
        ));
        let ai_client =
            build_genai_client_with_local(ai_keystore.clone(), local_ai_registry.clone())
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
        let source_editor_observe_sub = cx.observe(&source_editor, |this, _, cx| {
            if !this.file_notes_cards.is_empty() || this.editing_file_note.is_some() {
                cx.notify();
            }
        });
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
            studio.saved_window_bounds = Some(SavedWindowBounds::from_window_bounds(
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
                studio.saved_window_bounds = Some(SavedWindowBounds::from_window_bounds(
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

        let dock = initial_dock.clamped();
        let show_sidebar = dock.show_sidebar;
        let show_editor = dock.show_editor;
        let show_diagnostics = dock.show_diagnostics;
        let show_notes = dock.show_notes;
        let show_history = dock.show_history;
        let show_ai_chat = dock.show_ai_chat;
        let left_sidebar_width = dock.left_sidebar_width;
        let notes_panel_width = dock.notes_panel_width;
        let history_panel_width = dock.history_panel_width;
        let ai_panel_width = dock.ai_panel_width;
        let diagnostics_height = dock.diagnostics_height;
        let ai_session = WindowAiSession::new();
        let ui_state_path = (!persist_disabled)
            .then(PersistedUiState::ui_state_path)
            .flatten();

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
        let message_editor_panel = cx.new(|cx| MessageEditorPanel::new(window, cx));
        let message_editor_panel_sub = cx.subscribe_in(
            &message_editor_panel,
            window,
            Self::on_message_editor_panel_event,
        );
        let import_wizard = cx.new(|cx| ImportWizardModal::new(window, cx));
        let import_wizard_sub =
            cx.subscribe_in(&import_wizard, window, Self::on_import_wizard_event);
        let glossary_view = cx.new(|cx| GlossaryView::new(window, cx));
        let glossary_view_sub =
            cx.subscribe_in(&glossary_view, window, Self::on_glossary_view_event);
        let term_editor_panel = cx.new(|cx| TermEditorPanel::new(window, cx));
        let term_editor_panel_sub =
            cx.subscribe_in(&term_editor_panel, window, Self::on_term_editor_panel_event);
        let glossary_wizard = cx.new(|cx| GlossaryWizardModal::new(window, cx));
        let glossary_wizard_sub =
            cx.subscribe_in(&glossary_wizard, window, Self::on_glossary_wizard_event);
        let notes_panel = cx.new(|cx| NotesPanelView::new(window, cx));
        let notes_panel_sub = cx.subscribe_in(&notes_panel, window, Self::on_notes_panel_event);
        let history_panel = cx.new(|cx| HistoryPanelView::new(window, cx));
        let history_panel_sub =
            cx.subscribe_in(&history_panel, window, Self::on_history_panel_event);
        let history_diff_modal = cx.new(HistoryDiffModal::new);
        let history_diff_modal_sub = cx.subscribe_in(
            &history_diff_modal,
            window,
            Self::on_history_diff_modal_event,
        );
        let toolbar_search_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(t(keys::TOOLBAR_SEARCH_PLACEHOLDER)));
        let toolbar_search_sub = cx.subscribe_in(
            &toolbar_search_input,
            window,
            Self::on_toolbar_search_input_event,
        );
        let (prompts_sys_path, prompts_quick_path) = (
            system_prompt_path().unwrap_or_else(|_| PathBuf::from("prompts/system.md")),
            quick_prompts_path().unwrap_or_else(|_| PathBuf::from("prompts/quick-prompts.md")),
        );
        let custom_system_prompt = load_system_prompt_from(&prompts_sys_path);
        let custom_quick_prompts = load_quick_prompts_from(&prompts_quick_path);
        let prompts_editor =
            cx.new(|cx| PromptsEditorView::new(prompts_sys_path, prompts_quick_path, window, cx));
        let prompts_editor_sub =
            cx.subscribe_in(&prompts_editor, window, Self::on_prompts_editor_event);

        let (extension_host, mut ext_rx) = StudioHost::channel();
        crate::extension::active_extension(cx).on_attach(extension_host.clone());
        let extension_cmd_task = cx.spawn_in(window, async move |this, cx| {
            while let Some(cmd) = ext_rx.recv().await {
                let _ = this.update_in(cx, |studio, window, cx| {
                    studio.handle_extension_command(cmd, window, cx);
                });
            }
        });

        let ai_transcript_logger = if persist_disabled {
            crate::ai::transcript::AiTranscriptLogger::disabled()
        } else {
            let logger = crate::ai::transcript::AiTranscriptLogger::new(
                crate::ai::transcript::transcripts_dir().ok(),
                settings.ai_transcript_logging,
                settings.ai_transcript_retention_days,
            );
            let logger_for_prune = logger.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = logger_for_prune.prune_expired();
                })
                .detach();
            logger
        };
        let quick_translate_session_id = polyglot_lib::new_uuid_v4();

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
            prompts_editor,
            editing_ai_prompts: false,
            custom_system_prompt,
            custom_quick_prompts,
            project_summary,
            command_palette,
            project_action_modal,
            message_editor_panel,
            message_editor_panel_open: false,
            message_editor_translate_task: None,
            message_editor_translate_target: None,
            message_editor_translate_lock_key: None,
            message_editor_translate_lock_guard: None,
            message_editor_translate_watch_mute: None,
            pending_auto_translate_advance: None,
            import_wizard,
            glossary_view,
            term_editor_panel,
            term_editor_panel_open: false,
            glossary_wizard,
            notes_panel,
            show_notes,
            notes_panel_width,
            notes_filter: NotesFilter::All,
            notes_locale_override: None,
            notes_search_query: String::new(),
            notes_refresh_gen: 0,
            notes_refresh_task: None,
            history_panel,
            history_diff_modal,
            show_history,
            history_panel_width,
            history_selected_locales: HashMap::new(),
            toolbar_search_input,
            toolbar_search_focused: false,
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
            saved_window_bounds: None,
            ui_state_path,
            persisted_window_key: None,
            pending_project_ui_restore: HashMap::new(),
            pending_output_restore: HashMap::new(),
            session_save_task: None,
            restoring_session: false,
            #[cfg(debug_assertions)]
            persist_disabled,
            chat_input,
            ai_chat_list_state: ListState::new(0, ListAlignment::Top, px(400.)),
            ai_keystore,
            local_ai_registry,
            ai_client,
            ai_providers,
            ai_transcript_logger,
            quick_translate_session_id,
            ai_models_loading: false,
            ai_has_models: false,
            model_select,
            selected_model,
            ai_session,
            settings_active_tab: 0,
            settings_expanded_provider: None,
            settings_show_all_providers: false,
            settings_key_inputs: HashMap::new(),
            settings_provider_search: None,
            settings_provider_search_sub: None,
            settings_max_tool_rounds_input: None,
            settings_max_tool_rounds_sub: None,
            settings_transcript_retention_input: None,
            settings_transcript_retention_sub: None,
            settings_profile_username_input: None,
            settings_profile_username_sub: None,
            settings_profile_lang_select: None,
            settings_profile_lang_sub: None,
            settings_key_error: None,
            settings_expanded_local_provider: None,
            settings_local_host_inputs: HashMap::new(),
            settings_local_port_inputs: HashMap::new(),
            settings_local_probe_status: HashMap::new(),
            settings_local_probe_tasks: HashMap::new(),
            settings_local_error: None,
            learned_spellcheck_words,
            file_dialog_error: None,
            file_dialog_ext: "mf2",
            file_dialog_sub: None,
            file_dialog_type_sub: None,
            tokio_rt,
            compile_tasks: HashMap::new(),
            build_all_task: None,
            model_load_task: None,
            watch_task: None,
            _watcher: None,
            db_path: None,
            db_known_present: false,
            screen: WindowScreen::Studio,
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
            history_filter: crate::history_panel::HistoryFilter::All,
            history_search_query: String::new(),
            history_entry_key_filter: None,
            history_cursor: None,
            history_page_cache: Vec::new(),
            sandbox_progress: SandboxProgress::Idle,
            sandbox_download_bytes: None,
            sandbox_task: None,
            _sandbox_size_task: None,
            archive_progress: archive::ArchiveProgressState::Idle,
            archive_task: None,
            last_self_save: None,
            pending_source_save: None,
            source_save_task: None,
            file_note_gutter_rows,
            file_notes_mf2_index: std::rc::Rc::new(std::cell::RefCell::new(
                crate::editor_notes::Mf2LineIndex::default(),
            )),
            file_notes_cards: Vec::new(),
            file_notes_open: false,
            editing_file_note: None,
            file_note_input: None,
            context_menu_note_row: std::rc::Rc::new(std::cell::Cell::new(None)),
            window_id,
            persist_empty_session: true,
            extension_host,
            _extension_cmd_task: Some(extension_cmd_task),
            overlays: OverlayStack::default(),
            _subscriptions: vec![
                sub,
                source_editor_observe_sub,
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
                message_editor_panel_sub,
                import_wizard_sub,
                glossary_view_sub,
                term_editor_panel_sub,
                glossary_wizard_sub,
                notes_panel_sub,
                history_panel_sub,
                history_diff_modal_sub,
                toolbar_search_sub,
                prompts_editor_sub,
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

    /// Returns a cloneable [`StudioHost`] handle for sending [`HostCommand`]s to this window.
    pub fn extension_host(&self) -> StudioHost {
        self.extension_host.clone()
    }

    /// Returns the identifier of the topmost active extension overlay, if any.
    pub fn active_extension_modal(&self) -> Option<&str> {
        self.overlays.active_extension_id()
    }

    /// Returns whether `id` is currently open on the window's [`OverlayStack`].
    pub fn is_overlay_open(&self, id: &OverlayId) -> bool {
        self.overlays.is_open(id)
    }

    pub(super) fn open_overlay(
        &mut self,
        id: OverlayId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let return_focus = window.focused(cx).map(|h| h.downgrade());
        self.overlays.open(id, return_focus);
        cx.notify();
    }

    pub(super) fn close_overlay(
        &mut self,
        id: &OverlayId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(return_focus) = self.overlays.close(id) {
            self.restore_focus_after_overlay_close(return_focus, window, cx);
            if let Some(ext_id) = id.extension_id() {
                self.emit_extension_event(
                    StudioEvent::OverlayClosed {
                        id: ext_id.to_string(),
                    },
                    cx,
                );
                self.persist_session(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn close_overlay_without_focus(&mut self, id: &OverlayId) {
        let _ = self.overlays.close_immediately(id);
    }

    fn restore_focus_after_overlay_close(
        &self,
        return_focus: Option<gpui_kit::WeakFocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) || window.has_active_sheet(cx) {
            return;
        }
        let target = return_focus
            .and_then(|weak| weak.upgrade())
            .filter(|handle| handle.is_rendered(window))
            .unwrap_or_else(|| self.focus_handle.clone());
        target.focus(window, cx);
    }

    fn render_overlay_layers(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let now = Instant::now();
        let (still_animating, finished_closed) = self.overlays.advance_animations(now);
        if still_animating {
            window.request_animation_frame();
        }
        let mut ext_overlay_closed = false;
        for (closed_id, return_focus) in finished_closed {
            self.restore_focus_after_overlay_close(return_focus, window, cx);
            if let Some(ext_id) = closed_id.extension_id() {
                self.emit_extension_event(
                    StudioEvent::OverlayClosed {
                        id: ext_id.to_string(),
                    },
                    cx,
                );
                ext_overlay_closed = true;
            }
        }
        if ext_overlay_closed {
            self.persist_session(cx);
        }

        let entries = self.overlays.ordered_entries();
        let mut rendered = Vec::with_capacity(entries.len());
        for (ix, entry) in entries.into_iter().enumerate() {
            if let Some(el) = self.render_single_overlay(&entry, ix, now, window, cx) {
                rendered.push(
                    deferred(el)
                        .with_priority(entry.tier.deferred_priority())
                        .into_any_element(),
                );
            }
        }
        rendered
    }

    fn render_single_overlay(
        &self,
        entry: &OverlayEntry,
        ix: usize,
        now: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match &entry.id {
            OverlayId::ToolbarSearch => {
                (!self.all_panels_hidden()).then(|| self.render_toolbar_search_dropdown(cx))
            }
            OverlayId::CommandPalette => Some(self.command_palette.clone().into_any_element()),
            OverlayId::ProjectActionModal => {
                Some(self.project_action_modal.clone().into_any_element())
            }
            OverlayId::ImportWizard => Some(self.import_wizard.clone().into_any_element()),
            OverlayId::GlossaryWizard => Some(self.glossary_wizard.clone().into_any_element()),
            OverlayId::HistoryDiffModal => Some(self.history_diff_modal.clone().into_any_element()),
            OverlayId::ExtensionSidePanel(id) => {
                let inner = crate::extension::active_extension(cx).render_overlay(
                    id,
                    ExtensionOverlaySlot::SidePanel,
                    &self.extension_host,
                    window,
                    cx,
                )?;
                let (right_offset, opacity) = match entry.anim {
                    Some(anim) => {
                        let (r, o, _) = anim.sample(EXTENSION_SIDE_PANEL_WIDTH_PX, now);
                        (r, o)
                    }
                    None => (0.0, 1.0),
                };
                Some(
                    div()
                        .id(("extension-side-panel-host", ix))
                        .absolute()
                        .top(gpui_kit::component::TITLE_BAR_HEIGHT)
                        .right(px(right_offset))
                        .bottom_0()
                        .w(px(EXTENSION_SIDE_PANEL_WIDTH_PX))
                        .opacity(opacity)
                        .child(inner)
                        .into_any_element(),
                )
            }
            OverlayId::ExtensionModal(id) => crate::extension::active_extension(cx).render_overlay(
                id,
                ExtensionOverlaySlot::Modal,
                &self.extension_host,
                window,
                cx,
            ),
        }
    }

    pub(super) fn emit_extension_event(&self, event: StudioEvent, cx: &App) {
        crate::extension::active_extension(cx).on_event(event);
    }

    pub(super) fn dispatch_extension_action(
        &mut self,
        action_id: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.emit_extension_event(
            StudioEvent::ActionTriggered {
                action_id: action_id.to_string(),
            },
            cx,
        );
    }

    pub(super) fn handle_extension_command(
        &mut self,
        cmd: HostCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            HostCommand::Notify {
                kind,
                title,
                message,
            } => {
                let mut notif = match kind {
                    NotificationKind::Info => Notification::info(message),
                    NotificationKind::Success => Notification::success(message),
                    NotificationKind::Warning => Notification::warning(message),
                    NotificationKind::Error => Notification::error(message),
                };
                if let Some(title) = title {
                    notif = notif.title(title);
                }
                window.push_notification(notif, cx);
            }
            HostCommand::ReloadProject {
                root_dir,
                touched_keys,
            } => {
                let target = canonical_config_key(&root_dir);
                let matching: Vec<usize> = self
                    .model
                    .projects
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| canonical_config_key(&p.root_dir) == target)
                    .map(|(ix, _)| ix)
                    .collect();
                let has_dirty_editor = self.source_save_task.is_some();
                let _ = touched_keys;
                for proj_ix in matching {
                    if !has_dirty_editor {
                        let _ = self.model.reload_project(proj_ix);
                    }
                    if self.model.active_project_ix == Some(proj_ix) {
                        self.sync_project_summary_view(false, window, cx);
                    }
                    self.schedule_compile(proj_ix, Duration::from_millis(20), window, cx);
                }
                self.refresh_tree(cx);
                self.invalidate_history_cache();
                self.schedule_history_refresh(HistoryRefreshReason::DataChanged, cx);
                cx.notify();
            }
            HostCommand::OpenModal { modal_id } => {
                self.open_overlay(OverlayId::ExtensionModal(modal_id), window, cx);
                self.persist_session(cx);
            }
            HostCommand::CloseModal => {
                if let Some((ext_id, return_focus)) = self.overlays.close_topmost_extension() {
                    self.restore_focus_after_overlay_close(return_focus, window, cx);
                    self.emit_extension_event(StudioEvent::OverlayClosed { id: ext_id }, cx);
                    self.persist_session(cx);
                    cx.notify();
                }
            }
            HostCommand::OpenOverlay { id, slot } => {
                let overlay_id = match slot {
                    ExtensionOverlaySlot::SidePanel => OverlayId::ExtensionSidePanel(id),
                    ExtensionOverlaySlot::Modal => OverlayId::ExtensionModal(id),
                };
                self.open_overlay(overlay_id, window, cx);
                self.persist_session(cx);
            }
            HostCommand::CloseOverlay { id } => {
                let (removed_now, return_focus) = self.overlays.close_extension_by_id(&id);
                if removed_now {
                    self.restore_focus_after_overlay_close(return_focus, window, cx);
                    self.emit_extension_event(StudioEvent::OverlayClosed { id }, cx);
                }
                self.persist_session(cx);
                cx.notify();
            }
            HostCommand::RefreshUi => {
                cx.notify();
                window.refresh();
            }
        }
    }

    /// Defers restoring focus to [`PolyglotStudio`] when no modal dialog or sheet is active.
    fn defer_restore_studio_focus(
        focus_handle: FocusHandle,
        only_if_lost: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.defer(cx, move |window, cx| {
            if window.has_active_dialog(cx) || window.has_active_sheet(cx) {
                return;
            }
            if only_if_lost && window.focused(cx).is_some() {
                return;
            }
            focus_handle.focus(window, cx);
        });
    }

    /// Opens a modal dialog and guarantees focus returns to [`PolyglotStudio`] when it closes,
    /// preventing macOS menu items from greying out or studio key bindings from stopping.
    pub(super) fn open_studio_dialog<F>(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        build: F,
    ) where
        F: Fn(
                gpui_kit::component::dialog::Dialog,
                &mut Window,
                &mut App,
            ) -> gpui_kit::component::dialog::Dialog
            + 'static,
    {
        if window.focused(cx).is_none() {
            self.focus_handle.focus(window, cx);
        }
        let focus_handle = self.focus_handle.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            let restore = focus_handle.clone();
            build(dialog, window, cx).on_close(move |_, window, cx| {
                Self::defer_restore_studio_focus(restore.clone(), false, window, cx);
            })
        });
    }

    fn open_error_dialog(
        title: String,
        detail: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let studio = cx.entity().clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let studio_for_close = studio.clone();
            dialog
                .title(title.clone())
                .w(px(460.))
                .on_close(move |_, window, cx| {
                    let focus_handle = studio_for_close.read(cx).focus_handle.clone();
                    Self::defer_restore_studio_focus(focus_handle, false, window, cx);
                })
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(detail.clone()),
                )
        });
    }

    /// Shows or hides the bottom diagnostics panel and updates menu checkmarks and persisted layout.
    pub fn set_diagnostics_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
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

    pub(super) fn toggle_editor_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.show_editor && self.message_editor_panel_open {
            self.guard_unsaved_message_editor(window, cx, |studio, window, cx| {
                studio.close_message_editor_panel_unchecked(window, cx);
                studio.set_editor_visible(false, cx);
            });
            return;
        }
        if self.show_editor && self.term_editor_panel_open {
            self.guard_unsaved_term_editor(window, cx, |studio, window, cx| {
                studio.close_term_editor_panel_unchecked(window, cx);
                studio.set_editor_visible(false, cx);
            });
            return;
        }
        self.set_editor_visible(!self.show_editor, cx);
        if !self.show_editor {
            self.focus_handle.focus(window, cx);
        }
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

    /// Transitions this window to `next` [`WindowScreen`], cleaning up workspace-scoped overlays
    /// when leaving [`WindowScreen::Studio`] without mutating saved dock panel layout flags, and
    /// emitting [`StudioEvent::ScreenChanged`] to the active extension.
    pub(super) fn transition_screen(
        &mut self,
        next: WindowScreen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev_mode = self.screen.mode();
        let next_mode = next.mode();
        self.screen = next;

        if next_mode != ScreenMode::Studio {
            let dismissed = self.overlays.clear_all();
            self.file_notes_open = false;
            self.editing_file_note = None;
            self.file_note_input = None;
            for id in dismissed {
                if let Some(ext_id) = id.extension_id() {
                    self.emit_extension_event(
                        StudioEvent::OverlayClosed {
                            id: ext_id.to_string(),
                        },
                        cx,
                    );
                }
            }
            if !window.has_active_dialog(cx) && !window.has_active_sheet(cx) {
                self.focus_handle.focus(window, cx);
            }
        } else if self.dock_all_panels_hidden() {
            self.show_sidebar = true;
            self.show_editor = true;
        }

        if prev_mode != next_mode {
            self.emit_extension_event(StudioEvent::ScreenChanged { mode: next_mode }, cx);
            self.sync_app_menus(cx);
        }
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

    fn open_translation_store(&self) -> Result<TranslationStore, polyglot_lib::PolyglotError> {
        match self.db_path.as_deref() {
            Some(path) => TranslationStore::open_at(path),
            None => TranslationStore::open_default(),
        }
    }

    fn render_center_pane(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
            .child(resizable_panel().visible(self.show_editor).child({
                let active_is_glossary = !self.editing_workspace_config
                    && !self.editing_ai_prompts
                    && matches!(
                        self.model
                            .active_project()
                            .and_then(|p| p.active_doc.as_ref()),
                        Some(ActiveDocument::Glossary { .. })
                    );
                if self.message_editor_panel_open {
                    h_resizable("polyglot-editor-preview-split")
                        .child(resizable_panel().child(self.render_center_editor(window, cx)))
                        .child(
                            resizable_panel()
                                .size_range(px(280.)..px(960.))
                                .child(self.message_editor_panel.clone()),
                        )
                        .into_any_element()
                } else if self.term_editor_panel_open && active_is_glossary {
                    h_resizable("polyglot-editor-term-split")
                        .child(resizable_panel().child(self.render_center_editor(window, cx)))
                        .child(
                            resizable_panel()
                                .size_range(px(280.)..px(960.))
                                .child(self.term_editor_panel.clone()),
                        )
                        .into_any_element()
                } else {
                    self.render_center_editor(window, cx).into_any_element()
                }
            }))
            .child(
                resizable_panel()
                    .visible(self.show_diagnostics)
                    .size(px(self.diagnostics_height))
                    .size_range(px(110.)..px(460.))
                    .child(self.render_diagnostics_panel(cx)),
            )
            .into_any_element()
    }

    fn handle_main_split_resize(
        &mut self,
        left: Option<f32>,
        notes: Option<f32>,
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
        if self.show_notes
            && let Some(w) = notes
            && w >= 260.0
        {
            self.notes_panel_width = w.clamp(260.0, 520.0);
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

#[cfg(debug_assertions)]
#[doc(hidden)]
impl PolyglotStudio {
    pub fn set_db_path_for_test(&mut self, path: PathBuf) {
        self.db_path = Some(path);
        self.db_known_present = true;
    }

    pub fn open_new_file_dialog_for_test(
        &mut self,
        project_ix: usize,
        locale: String,
        parent_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_new_file_dialog(project_ix, locale, parent_dir, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn submit_new_locale_file_for_test(
        &mut self,
        project_ix: usize,
        locale: &str,
        parent_dir: Option<&Path>,
        raw_name: &str,
        ext: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_new_locale_file(project_ix, locale, parent_dir, raw_name, ext, window, cx);
    }

    pub fn open_new_folder_dialog_for_test(
        &mut self,
        project_ix: usize,
        locale: String,
        parent_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_new_folder_dialog(project_ix, locale, parent_dir, window, cx);
    }

    pub fn submit_new_locale_folder_for_test(
        &mut self,
        project_ix: usize,
        locale: &str,
        parent_dir: Option<&Path>,
        raw_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_new_locale_folder(project_ix, locale, parent_dir, raw_name, window, cx);
    }

    pub fn open_rename_folder_dialog_for_test(
        &mut self,
        project_ix: usize,
        locale: String,
        old_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_rename_folder_dialog(project_ix, locale, old_path, window, cx);
    }

    pub fn submit_rename_locale_folder_for_test(
        &mut self,
        project_ix: usize,
        locale: &str,
        old_path: &Path,
        new_raw_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_rename_locale_folder(project_ix, locale, old_path, new_raw_name, window, cx);
    }

    pub fn open_delete_folder_dialog_for_test(
        &mut self,
        project_ix: usize,
        folder_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_delete_folder_dialog(project_ix, folder_path, window, cx);
    }

    pub fn open_rename_file_dialog_for_test(
        &mut self,
        project_ix: usize,
        locale: String,
        old_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_rename_file_dialog(project_ix, locale, old_path, window, cx);
    }

    pub fn submit_rename_locale_file_for_test(
        &mut self,
        project_ix: usize,
        locale: &str,
        old_path: &Path,
        new_raw_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_rename_locale_file(project_ix, locale, old_path, new_raw_name, window, cx);
    }

    pub fn open_delete_file_dialog_for_test(
        &mut self,
        project_ix: usize,
        locale: String,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_delete_file_dialog(project_ix, locale, path, window, cx);
    }

    pub fn open_delete_locale_dialog_for_test(
        &mut self,
        project_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_delete_locale_dialog(project_ix, locale, window, cx);
    }

    pub fn open_remove_target_dialog_for_test(
        &mut self,
        project_ix: usize,
        display_name: String,
        target_ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_remove_target_dialog(project_ix, display_name, target_ids, window, cx);
    }

    pub fn open_project_info_dialog_for_test(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_project_info_dialog(project_ix, window, cx);
    }

    pub fn open_workspace_info_dialog_for_test(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_workspace_info_dialog(workspace_ix, window, cx);
    }

    pub fn build_all_context_menus_for_test(
        view: Entity<PolyglotStudio>,
        window: &mut Window,
        cx: &mut App,
    ) -> usize {
        let mut count = 0usize;
        for has_other in [false, true] {
            let v = view.clone();
            let _menu = PopupMenu::build(window, cx, move |menu, _, _| {
                build_project_tab_context_menu(v, 0, has_other, menu)
            });
            count += 1;
        }
        let ids: Vec<String> = view.read(cx).node_meta.keys().cloned().collect();
        for item_id in ids {
            let v = view.clone();
            let _menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                build_tree_context_menu(v, &item_id, menu, window, cx)
            });
            count += 1;
        }
        count
    }

    pub fn open_glossary_wizard_for_test(
        &mut self,
        project_ix: usize,
        scope: GlossaryScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_glossary_wizard_with_scope(project_ix, scope, window, cx);
    }

    pub fn open_workspace_glossary_for_test(
        &mut self,
        workspace_ix: usize,
        glossary_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.open_workspace_glossary_document(workspace_ix, glossary_id, cx);
    }

    pub fn confirm_delete_glossary_for_test(
        &mut self,
        glossary_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm_delete_glossary(glossary_id, window, cx);
    }

    pub fn add_message_to_protected_glossary_for_test(
        &mut self,
        project_ix: Option<usize>,
        key: &str,
        source_preview: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_message_to_protected_glossary(project_ix, key, source_preview, window, cx);
    }

    pub fn drive_ai_turn_events_for_test(
        &mut self,
        events: Vec<AgentEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ai_session.streaming = true;
        self.ai_session.current_turn_started_at = Some(Instant::now());
        let label = SharedString::from("OpenAI");
        for ev in events {
            self.handle_ai_turn_msg(&label, ai_chat::TurnChannelMsg::Event(ev), window, cx);
        }
    }

    pub fn finish_ai_session_for_test(
        &mut self,
        stopped: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_ai_session(stopped, window, cx);
    }

    pub fn clear_chat_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_chat(window, cx);
    }

    pub fn apply_model_catalog_for_test(
        &mut self,
        catalog: Vec<ProviderModels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_model_catalog(catalog, window, cx);
    }

    pub fn build_ai_scope_summary_for_test(&self) -> (bool, bool, usize) {
        let (prompt, target, keys) = self.build_active_ai_scope();
        (prompt.is_some(), target.is_some(), keys.len())
    }

    pub fn format_usage_helpers_for_test() -> (Option<(String, String)>, String, String) {
        let usage = TokenUsage {
            input_tokens: 1200,
            output_tokens: 450,
            cached_tokens: 200,
            reasoning_tokens: 100,
        };
        let badge = format_turn_usage_badge(Some(usage), Some(Duration::from_millis(2400)));
        let tip_full = format_usage_tooltip(usage, Some(Duration::from_millis(2400)), true);
        let tip_empty = format_usage_tooltip(
            TokenUsage::default(),
            Some(Duration::from_millis(1200)),
            false,
        );
        (badge, tip_full, tip_empty)
    }

    pub fn add_target_locale_for_test(
        &mut self,
        project_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_target_locale(project_ix, locale, window, cx);
    }

    pub fn add_target_locale_to_workspace_for_test(
        &mut self,
        workspace_ix: usize,
        locale: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_target_locale_to_workspace(workspace_ix, locale, window, cx);
    }

    pub fn add_output_target_for_test(
        &mut self,
        project_ix: usize,
        format: TargetFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_output_target(project_ix, format, window, cx);
    }

    pub fn handle_new_project_dir_for_test(
        &mut self,
        dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_new_project_dir(dir, window, cx);
    }

    pub fn handle_watched_paths_batch_for_test(
        &mut self,
        batch: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_watched_paths_batch(batch, window, cx);
    }

    pub fn close_workspace_for_test(
        &mut self,
        workspace_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_workspace(workspace_ix, window, cx);
    }

    pub fn run_project_ops_for_test(
        &mut self,
        project_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remove_stale_keys_for_scope(project_ix, None, window, cx);
        self.sync_missing_keys_for_scope(project_ix, None, window, cx);
        self.enforce_protected_terms_for_scope(project_ix, None, window, cx);
        self.format_all_project_files(window, cx);
        self.build_projects_with_notification(vec![project_ix], window, cx);
    }
}
