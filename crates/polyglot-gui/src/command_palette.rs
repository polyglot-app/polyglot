use crate::i18n::{keys, t};
use crate::with_tooltip;
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke, ListAlignment, ListState,
    MouseButton, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, list, px,
};
use tracing::debug;

const PANEL_WIDTH_PX: f32 = 520.0;
const LIST_MAX_HEIGHT_PX: f32 = 340.0;
const LIST_OVERDRAW_PX: f32 = 300.0;

/// Visual section grouping for commands in the command palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandGroup {
    /// Translation, locale and terminology commands.
    Translate,
    /// AI-assisted translation commands.
    AiAssistant,
    /// Project, file and build management commands.
    Projects,
    /// Panel visibility and project tab navigation commands.
    View,
    /// Application window management commands.
    Windows,
    /// Unheaded footer commands displayed below a divider.
    Footer,
}

impl CommandGroup {
    /// Returns the localization key for this group's heading, or `None` for the footer group.
    pub fn heading_key(self) -> Option<&'static str> {
        match self {
            Self::Translate => Some(keys::COMMAND_GROUP_TRANSLATE),
            Self::AiAssistant => Some(keys::COMMAND_GROUP_AI_ASSISTANT),
            Self::Projects => Some(keys::COMMAND_GROUP_PROJECTS),
            Self::View => Some(keys::COMMAND_GROUP_VIEW),
            Self::Windows => Some(keys::COMMAND_GROUP_WINDOWS),
            Self::Footer => None,
        }
    }
}

/// Descriptor for a mocked command entry displayed in the command palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    /// Unique stable identifier for the command.
    pub id: &'static str,
    /// Visual section in which the command appears.
    pub group: CommandGroup,
    /// Localization key for the command's display label.
    pub label_key: &'static str,
    /// Additional English search keywords matched during filtering.
    pub keywords: &'static [&'static str],
    /// Platform-formatted GPUI shortcut string displayed alongside the command.
    pub shortcut: &'static str,
    /// Leading icon rendered in the command row.
    pub icon: IconName,
}

#[cfg(target_os = "macos")]
macro_rules! primary_shortcut {
    ($rest:literal) => {
        concat!("cmd-", $rest)
    };
}

#[cfg(not(target_os = "macos"))]
macro_rules! primary_shortcut {
    ($rest:literal) => {
        concat!("ctrl-", $rest)
    };
}

/// Shortcut to open application settings.
pub const OPEN_SETTINGS_SHORTCUT: &str = primary_shortcut!(",");
/// Shortcut to open an existing project.
pub const OPEN_PROJECT_SHORTCUT: &str = primary_shortcut!("o");
/// Shortcut to open a new application window.
pub const NEW_WINDOW_SHORTCUT: &str = primary_shortcut!("n");
/// Shortcut to create a new project.
pub const NEW_PROJECT_SHORTCUT: &str = primary_shortcut!("shift-n");
/// Shortcut to import localizations into a project.
pub const IMPORT_PROJECT_SHORTCUT: &str = primary_shortcut!("shift-i");
/// Shortcut to save unsaved changes in the active text editor file.
pub const SAVE_FILE_SHORTCUT: &str = primary_shortcut!("s");
/// Shortcut to close the active project tab.
pub const CLOSE_PROJECT_TAB_SHORTCUT: &str = primary_shortcut!("w");
/// Shortcut to close the current application window.
pub const CLOSE_WINDOW_SHORTCUT: &str = primary_shortcut!("shift-w");
/// Shortcut to build the active project.
pub const BUILD_PROJECT_SHORTCUT: &str = primary_shortcut!("b");
/// Shortcut to focus the toolbar search input.
pub const FOCUS_SEARCH_SHORTCUT: &str = primary_shortcut!("k");
/// Shortcut to open the command palette.
pub const COMMAND_PALETTE_SHORTCUT: &str = primary_shortcut!("shift-p");
/// Shortcut to add a language to a project.
pub const ADD_LANGUAGE_SHORTCUT: &str = primary_shortcut!("alt-l");
/// Shortcut to sync keys and update translations with the AI assistant.
pub const UPDATE_TRANSLATIONS_SHORTCUT: &str = primary_shortcut!("alt-t");
/// Shortcut to create a new glossary.
pub const NEW_GLOSSARY_SHORTCUT: &str = primary_shortcut!("alt-g");
/// Shortcut to import an existing glossary.
pub const IMPORT_GLOSSARY_SHORTCUT: &str = primary_shortcut!("alt-shift-g");
/// Shortcut to enforce protected glossary terms.
pub const ENFORCE_PROTECTED_TERMS_SHORTCUT: &str = primary_shortcut!("alt-shift-p");
/// Shortcut to sync missing keys from the source locale.
pub const SYNC_MISSING_KEYS_SHORTCUT: &str = primary_shortcut!("alt-shift-s");
/// Shortcut to remove stale target-only keys.
pub const REMOVE_STALE_KEYS_SHORTCUT: &str = primary_shortcut!("alt-shift-r");
/// Shortcut to show the project summary view.
pub const SHOW_PROJECT_SHORTCUT: &str = primary_shortcut!("alt-p");
/// Shortcut to create a new source file.
pub const NEW_SOURCE_FILE_SHORTCUT: &str = primary_shortcut!("alt-n");
/// Shortcut to add an output target.
pub const ADD_TARGET_SHORTCUT: &str = primary_shortcut!("alt-b");
/// Shortcut to toggle the left project sidebar.
pub const TOGGLE_SIDEBAR_SHORTCUT: &str = primary_shortcut!("alt-s");
/// Shortcut to toggle the center editor pane.
pub const TOGGLE_EDITOR_SHORTCUT: &str = primary_shortcut!("alt-e");
/// Shortcut to toggle the diagnostics panel.
pub const TOGGLE_DIAGNOSTICS_SHORTCUT: &str = primary_shortcut!("shift-m");
/// Shortcut to toggle the right-hand Notes panel.
pub const TOGGLE_NOTES_PANEL_SHORTCUT: &str = primary_shortcut!("alt-shift-n");
/// Shortcut to toggle the History & Time Travel panel.
pub const TOGGLE_HISTORY_PANEL_SHORTCUT: &str = primary_shortcut!("alt-shift-h");
/// Shortcut to toggle the AI assistant panel.
pub const TOGGLE_AI_ASSISTANT_SHORTCUT: &str = primary_shortcut!("alt-a");
/// Shortcut to switch to the next project tab.
pub const NEXT_PROJECT_TAB_SHORTCUT: &str = primary_shortcut!("shift-]");
/// Shortcut to switch to the previous project tab.
pub const PREV_PROJECT_TAB_SHORTCUT: &str = primary_shortcut!("shift-[");
/// Shortcut to cycle focus to the next application window.
pub const SWITCH_WINDOW_SHORTCUT: &str = primary_shortcut!("`");

/// Returns the mocked catalog of commands shown in the command palette.
pub fn mock_commands() -> &'static [CommandSpec] {
    &[
        // Translate
        CommandSpec {
            id: "add-language",
            group: CommandGroup::Translate,
            label_key: keys::COMMAND_ADD_LANGUAGE,
            keywords: &["locale", "language", "i18n", "bcp47", "translate"],
            shortcut: ADD_LANGUAGE_SHORTCUT,
            icon: IconName::Languages,
        },
        CommandSpec {
            id: "new-glossary",
            group: CommandGroup::Translate,
            label_key: keys::COMMAND_NEW_GLOSSARY,
            keywords: &[
                "glossary",
                "termbase",
                "protected",
                "terminology",
                "forbidden",
                "create",
                "new",
            ],
            shortcut: NEW_GLOSSARY_SHORTCUT,
            icon: IconName::BookOpen,
        },
        CommandSpec {
            id: "import-glossary",
            group: CommandGroup::Translate,
            label_key: keys::COMMAND_IMPORT_GLOSSARY,
            keywords: &[
                "glossary", "termbase", "import", "tbx", "csv", "tsv", "json",
            ],
            shortcut: IMPORT_GLOSSARY_SHORTCUT,
            icon: IconName::FolderOpen,
        },
        CommandSpec {
            id: "enforce-protected-terms",
            group: CommandGroup::Translate,
            label_key: keys::COMMAND_ENFORCE_PROTECTED_TERMS,
            keywords: &[
                "protected",
                "terms",
                "glossary",
                "enforce",
                "revert",
                "dnt",
                "do not translate",
                "lock",
            ],
            shortcut: ENFORCE_PROTECTED_TERMS_SHORTCUT,
            icon: IconName::Lock,
        },
        CommandSpec {
            id: "sync-missing-keys",
            group: CommandGroup::Translate,
            label_key: keys::COMMAND_SYNC_MISSING_KEYS,
            keywords: &[
                "sync", "missing", "keys", "stale", "extra", "delete", "locale", "target", "source",
            ],
            shortcut: SYNC_MISSING_KEYS_SHORTCUT,
            icon: IconName::RefreshCw,
        },
        CommandSpec {
            id: "remove-stale-keys",
            group: CommandGroup::Translate,
            label_key: keys::COMMAND_REMOVE_STALE_KEYS,
            keywords: &[
                "stale",
                "extraneous",
                "extra",
                "remove",
                "delete",
                "prune",
                "clean",
                "keys",
                "orphan",
            ],
            shortcut: REMOVE_STALE_KEYS_SHORTCUT,
            icon: IconName::Trash,
        },
        // AI Assistant
        CommandSpec {
            id: "edit-ai-prompts",
            group: CommandGroup::AiAssistant,
            label_key: keys::COMMAND_EDIT_AI_PROMPTS,
            keywords: &[
                "ai",
                "prompt",
                "prompts",
                "system",
                "quick",
                "instructions",
                "markdown",
                "customize",
            ],
            shortcut: "",
            icon: IconName::Bot,
        },
        CommandSpec {
            id: "update-translations",
            group: CommandGroup::AiAssistant,
            label_key: keys::COMMAND_UPDATE_TRANSLATIONS,
            keywords: &[
                "translate",
                "update",
                "translation",
                "ai",
                "assistant",
                "sync",
                "missing",
                "keys",
                "message",
                "terminology",
                "protected",
                "build",
            ],
            shortcut: UPDATE_TRANSLATIONS_SHORTCUT,
            icon: IconName::Bot,
        },
        // Windows
        CommandSpec {
            id: "new-window",
            group: CommandGroup::Windows,
            label_key: keys::COMMAND_NEW_WINDOW,
            keywords: &["window", "new", "open", "frame"],
            shortcut: NEW_WINDOW_SHORTCUT,
            icon: IconName::Plus,
        },
        CommandSpec {
            id: "switch-window",
            group: CommandGroup::Windows,
            label_key: keys::COMMAND_SWITCH_WINDOW,
            keywords: &["window", "switch", "next", "focus", "cycle"],
            shortcut: SWITCH_WINDOW_SHORTCUT,
            icon: IconName::ArrowRight,
        },
        // Projects
        CommandSpec {
            id: "new-project",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_NEW_PROJECT,
            keywords: &["create", "init", "project"],
            shortcut: NEW_PROJECT_SHORTCUT,
            icon: IconName::Plus,
        },
        CommandSpec {
            id: "open-project",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_OPEN_PROJECT,
            keywords: &["folder", "workspace", "open", "toml"],
            shortcut: OPEN_PROJECT_SHORTCUT,
            icon: IconName::Folder,
        },
        CommandSpec {
            id: "import-localizations",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_IMPORT_LOCALIZATIONS,
            keywords: &[
                "import", "migrate", "convert", "android", "apple", "xliff", "po", "arb", "json",
                "yaml",
            ],
            shortcut: IMPORT_PROJECT_SHORTCUT,
            icon: IconName::FolderOpen,
        },
        CommandSpec {
            id: "open-sandbox",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_OPEN_SANDBOX,
            keywords: &["sandbox", "sample", "demo", "example", "try", "explore"],
            shortcut: "",
            icon: IconName::FlaskConical,
        },
        CommandSpec {
            id: "reset-sandbox",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_RESET_SANDBOX,
            keywords: &["sandbox", "sample", "reset", "fresh", "redownload"],
            shortcut: "",
            icon: IconName::RefreshCw,
        },
        CommandSpec {
            id: "manage-database",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_MANAGE_DATABASE,
            keywords: &[
                "database", "sqlite", "storage", "purge", "delete", "clean", "fts", "index",
                "cache",
            ],
            shortcut: "",
            icon: IconName::Trash,
        },
        CommandSpec {
            id: "show-project",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_SHOW_PROJECT,
            keywords: &["summary", "overview", "project", "dashboard"],
            shortcut: SHOW_PROJECT_SHORTCUT,
            icon: IconName::FolderOpen,
        },
        CommandSpec {
            id: "build-project",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_BUILD_PROJECT,
            keywords: &["compile", "generate", "targets", "build", "all"],
            shortcut: BUILD_PROJECT_SHORTCUT,
            icon: IconName::RefreshCw,
        },
        CommandSpec {
            id: "build-messages",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_BUILD_MESSAGES,
            keywords: &["compile", "build", "messages", "mf2", "ftl", "targets"],
            shortcut: "",
            icon: IconName::RefreshCw,
        },
        CommandSpec {
            id: "build-documents",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_BUILD_DOCUMENTS,
            keywords: &[
                "compile",
                "build",
                "documents",
                "md",
                "txt",
                "markdown",
                "prompts",
            ],
            shortcut: "",
            icon: IconName::File,
        },
        CommandSpec {
            id: "format-files",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_FORMAT_FILES,
            keywords: &[
                "format",
                "whitespace",
                "normalize",
                "indent",
                "tidy",
                "mf2",
                "ftl",
                "fluent",
            ],
            shortcut: primary_shortcut!("alt-shift-f"),
            icon: IconName::FileCode,
        },
        CommandSpec {
            id: "new-source-file",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_NEW_SOURCE_FILE,
            keywords: &[
                "file", "ftl", "mf2", "md", "txt", "markdown", "source", "create",
            ],
            shortcut: NEW_SOURCE_FILE_SHORTCUT,
            icon: IconName::FileCode,
        },
        CommandSpec {
            id: "new-folder",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_NEW_FOLDER,
            keywords: &[
                "folder",
                "directory",
                "nested",
                "subfolder",
                "create",
                "new",
            ],
            shortcut: "",
            icon: IconName::FolderPlus,
        },
        CommandSpec {
            id: "add-target",
            group: CommandGroup::Projects,
            label_key: keys::COMMAND_ADD_TARGET,
            keywords: &["output", "format", "export", "build", "target"],
            shortcut: ADD_TARGET_SHORTCUT,
            icon: IconName::Target,
        },
        // View
        CommandSpec {
            id: "toggle-sidebar",
            group: CommandGroup::View,
            label_key: keys::COMMAND_TOGGLE_SIDEBAR,
            keywords: &[
                "sidebar",
                "tree",
                "explorer",
                "navigation",
                "files",
                "panel",
                "view",
            ],
            shortcut: TOGGLE_SIDEBAR_SHORTCUT,
            icon: IconName::PanelLeft,
        },
        CommandSpec {
            id: "toggle-editor",
            group: CommandGroup::View,
            label_key: keys::COMMAND_TOGGLE_EDITOR,
            keywords: &[
                "editor", "code", "document", "summary", "center", "panel", "view",
            ],
            shortcut: TOGGLE_EDITOR_SHORTCUT,
            icon: IconName::SquareTerminal,
        },
        CommandSpec {
            id: "toggle-diagnostics",
            group: CommandGroup::View,
            label_key: keys::COMMAND_TOGGLE_DIAGNOSTICS,
            keywords: &["warnings", "errors", "problems", "diagnostics", "view"],
            shortcut: TOGGLE_DIAGNOSTICS_SHORTCUT,
            icon: IconName::CircleAlert,
        },
        CommandSpec {
            id: "toggle-notes",
            group: CommandGroup::View,
            label_key: keys::COMMAND_TOGGLE_NOTES,
            keywords: &["notes", "comments", "browse", "jump", "view"],
            shortcut: TOGGLE_NOTES_PANEL_SHORTCUT,
            icon: IconName::MessageSquareText,
        },
        CommandSpec {
            id: "toggle-history",
            group: CommandGroup::View,
            label_key: keys::COMMAND_TOGGLE_HISTORY,
            keywords: &[
                "history", "time", "travel", "revert", "undo", "changes", "view",
            ],
            shortcut: TOGGLE_HISTORY_PANEL_SHORTCUT,
            icon: IconName::Undo2,
        },
        CommandSpec {
            id: "toggle-ai-assistant",
            group: CommandGroup::View,
            label_key: keys::COMMAND_TOGGLE_AI_ASSISTANT,
            keywords: &["ai", "chat", "assistant", "translate", "view"],
            shortcut: TOGGLE_AI_ASSISTANT_SHORTCUT,
            icon: IconName::Bot,
        },
        CommandSpec {
            id: "next-project",
            group: CommandGroup::View,
            label_key: keys::COMMAND_NEXT_PROJECT,
            keywords: &["tab", "switch", "next", "project", "view"],
            shortcut: NEXT_PROJECT_TAB_SHORTCUT,
            icon: IconName::ChevronRight,
        },
        CommandSpec {
            id: "prev-project",
            group: CommandGroup::View,
            label_key: keys::COMMAND_PREV_PROJECT,
            keywords: &["tab", "switch", "previous", "project", "view"],
            shortcut: PREV_PROJECT_TAB_SHORTCUT,
            icon: IconName::ChevronRight,
        },
        // Footer (after divider)
        CommandSpec {
            id: "open-settings",
            group: CommandGroup::Footer,
            label_key: keys::COMMAND_OPEN_SETTINGS,
            keywords: &["preferences", "theme", "keys", "settings"],
            shortcut: OPEN_SETTINGS_SHORTCUT,
            icon: IconName::Settings2,
        },
    ]
}

/// Filters `commands` by case-insensitive multi-token substring match against
/// each command's localized label and keywords.
pub fn filter_commands(query: &str, commands: &[CommandSpec]) -> Vec<usize> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|part| part.to_lowercase())
        .collect();

    if tokens.is_empty() {
        return (0..commands.len()).collect();
    }

    commands
        .iter()
        .enumerate()
        .filter(|(_, cmd)| {
            let label = t(cmd.label_key).to_lowercase();
            tokens.iter().all(|token| {
                label.contains(token.as_str())
                    || cmd
                        .keywords
                        .iter()
                        .any(|kw| kw.to_lowercase().contains(token.as_str()))
            })
        })
        .map(|(ix, _)| ix)
        .collect()
}

/// Computes the next highlighted index with wrap-around when moving by `delta`.
pub fn step_selection(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let len_isize = len as isize;
    let cur = (current.min(len - 1)) as isize;
    (cur + delta).rem_euclid(len_isize) as usize
}

/// Parses a GPUI shortcut string (such as `"secondary-p"`) into a platform-formatted [`Kbd`].
pub fn kbd_for_shortcut(shortcut: &'static str) -> Kbd {
    match Keystroke::parse(shortcut) {
        Ok(stroke) => Kbd::new(stroke),
        Err(_) => Kbd::label(shortcut),
    }
}

/// Events emitted by [`CommandPaletteView`] to its parent studio view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandPaletteEvent {
    /// Emitted when the palette is dismissed without selecting a command.
    Closed,
    /// Emitted when the user confirms a built-in command.
    Selected {
        /// Identifier of the selected [`CommandSpec`].
        command_id: &'static str,
    },
    /// Emitted when the user confirms a command registered by a [`crate::StudioExtension`].
    ExtensionSelected {
        /// Identifier of the selected [`crate::ExtensionCommand`].
        command_id: String,
    },
}

#[derive(Clone, Debug)]
enum PaletteEntry {
    BuiltIn(CommandSpec),
    Extension(crate::extension::ExtensionCommand),
}

impl PaletteEntry {
    fn id(&self) -> &str {
        match self {
            Self::BuiltIn(cmd) => cmd.id,
            Self::Extension(cmd) => cmd.id.as_str(),
        }
    }

    fn group(&self) -> CommandGroup {
        match self {
            Self::BuiltIn(cmd) => cmd.group,
            Self::Extension(cmd) => cmd.group,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::BuiltIn(cmd) => t(cmd.label_key),
            Self::Extension(cmd) => cmd.label.clone(),
        }
    }

    fn icon(&self) -> IconName {
        match self {
            Self::BuiltIn(cmd) => cmd.icon,
            Self::Extension(cmd) => cmd.icon,
        }
    }

    fn kbd(&self) -> Option<Kbd> {
        match self {
            Self::BuiltIn(cmd) if !cmd.shortcut.is_empty() => Some(kbd_for_shortcut(cmd.shortcut)),
            Self::BuiltIn(_) => None,
            Self::Extension(cmd) => cmd
                .shortcut
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|s| Kbd::label(s.to_string())),
        }
    }

    fn matches_tokens(&self, tokens: &[String]) -> bool {
        let label = self.label().to_lowercase();
        tokens.iter().all(|token| {
            label.contains(token.as_str())
                || match self {
                    Self::BuiltIn(cmd) => cmd
                        .keywords
                        .iter()
                        .any(|kw| kw.to_lowercase().contains(token.as_str())),
                    Self::Extension(cmd) => cmd
                        .keywords
                        .iter()
                        .any(|kw| kw.to_lowercase().contains(token.as_str())),
                }
        })
    }
}

fn filter_entries(query: &str, entries: &[PaletteEntry]) -> Vec<usize> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return (0..entries.len()).collect();
    }
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.matches_tokens(&tokens))
        .map(|(ix, _)| ix)
        .collect()
}

fn build_all_entries(
    extension_commands: Vec<crate::extension::ExtensionCommand>,
) -> Vec<PaletteEntry> {
    let mut entries: Vec<PaletteEntry> = mock_commands()
        .iter()
        .copied()
        .map(PaletteEntry::BuiltIn)
        .collect();
    for ext_cmd in extension_commands {
        let insert_at = entries
            .iter()
            .rposition(|e| e.group() == ext_cmd.group)
            .map(|ix| ix + 1)
            .unwrap_or(entries.len());
        entries.insert(insert_at, PaletteEntry::Extension(ext_cmd));
    }
    entries
}

#[derive(Clone, Copy, Debug)]
enum PaletteRow {
    Heading {
        heading_key: &'static str,
        has_prev: bool,
    },
    Divider,
    Command {
        filtered_ix: usize,
        cmd_ix: usize,
    },
}

fn build_palette_rows(entries: &[PaletteEntry], filtered_indices: &[usize]) -> Vec<PaletteRow> {
    let mut rows = Vec::with_capacity(filtered_indices.len() + 4);
    let mut last_group: Option<CommandGroup> = None;
    let mut has_any = false;

    for (filtered_ix, &cmd_ix) in filtered_indices.iter().enumerate() {
        let Some(entry) = entries.get(cmd_ix) else {
            continue;
        };
        let group = entry.group();
        if Some(group) != last_group {
            if let Some(heading_key) = group.heading_key() {
                rows.push(PaletteRow::Heading {
                    heading_key,
                    has_prev: has_any,
                });
            } else if has_any {
                rows.push(PaletteRow::Divider);
            }
            last_group = Some(group);
        }
        rows.push(PaletteRow::Command {
            filtered_ix,
            cmd_ix,
        });
        has_any = true;
    }

    rows
}

/// Snapshot of enabled/disabled command availability passed when opening [`CommandPaletteView`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommandPaletteContext {
    /// Whether AI assistant commands are enabled.
    pub ai_available: bool,
    /// Whether enforcing protected glossary terms is currently available.
    pub can_enforce_protected: bool,
    /// Whether syncing missing keys is currently available.
    pub can_sync_keys: bool,
    /// Whether removing stale keys is currently available.
    pub can_remove_stale_keys: bool,
    /// Whether formatting source files is currently available.
    pub can_format_files: bool,
}

/// Centered modal floating panel displaying a filterable list of commands.
pub struct CommandPaletteView {
    focus_handle: FocusHandle,
    filter_input: Entity<InputState>,
    commands: Vec<PaletteEntry>,
    filtered_indices: Vec<usize>,
    visual_rows: Vec<PaletteRow>,
    selected_ix: usize,
    ctx: CommandPaletteContext,
    list_state: ListState,
    last_selected_command_id: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CommandPaletteEvent> for CommandPaletteView {}

impl Focusable for CommandPaletteView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CommandPaletteView {
    /// Creates a new command palette view with an empty filter and default context.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = t(keys::COMMAND_PALETTE_PLACEHOLDER);
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let input_sub = cx.subscribe_in(&filter_input, window, Self::on_filter_input_event);

        let ext_cmds = crate::extension::active_extension(cx).command_palette_items();
        let commands = build_all_entries(ext_cmds);
        let filtered_indices: Vec<usize> = (0..commands.len()).collect();
        let visual_rows = build_palette_rows(&commands, &filtered_indices);
        let list_state =
            ListState::new(visual_rows.len(), ListAlignment::Top, px(LIST_OVERDRAW_PX));

        Self {
            focus_handle: cx.focus_handle(),
            filter_input,
            commands,
            filtered_indices,
            visual_rows,
            selected_ix: 0,
            ctx: CommandPaletteContext::default(),
            list_state,
            last_selected_command_id: None,
            _subscriptions: vec![input_sub],
        }
    }

    /// Resets the filter query and selection and focuses the filter input.
    pub fn open(
        &mut self,
        ctx: CommandPaletteContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ctx = ctx;
        let ext_cmds = crate::extension::active_extension(cx).command_palette_items();
        self.commands = build_all_entries(ext_cmds);
        self.filter_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.filtered_indices = (0..self.commands.len()).collect();
        self.visual_rows = build_palette_rows(&self.commands, &self.filtered_indices);
        self.selected_ix = self.first_enabled_filtered_ix().unwrap_or(0);
        self.list_state.reset(self.visual_rows.len());
        cx.notify();
    }

    fn is_entry_disabled(&self, entry: &PaletteEntry) -> bool {
        match entry {
            PaletteEntry::BuiltIn(cmd) => {
                (cmd.group == CommandGroup::AiAssistant && !self.ctx.ai_available)
                    || (cmd.id == "enforce-protected-terms" && !self.ctx.can_enforce_protected)
                    || (cmd.id == "sync-missing-keys" && !self.ctx.can_sync_keys)
                    || (cmd.id == "remove-stale-keys" && !self.ctx.can_remove_stale_keys)
                    || (cmd.id == "format-files" && !self.ctx.can_format_files)
            }
            PaletteEntry::Extension(_) => false,
        }
    }

    fn is_filtered_ix_disabled(&self, filtered_ix: usize) -> bool {
        self.filtered_indices
            .get(filtered_ix)
            .and_then(|&cmd_ix| self.commands.get(cmd_ix))
            .is_some_and(|entry| self.is_entry_disabled(entry))
    }

    fn first_enabled_filtered_ix(&self) -> Option<usize> {
        (0..self.filtered_indices.len()).find(|&ix| !self.is_filtered_ix_disabled(ix))
    }

    /// Returns the ID of the most recently confirmed mocked command.
    pub fn last_selected_command_id(&self) -> Option<&'static str> {
        self.last_selected_command_id
    }

    /// Returns the ID of the currently highlighted built-in command, if any.
    pub fn highlighted_command_id(&self) -> Option<&'static str> {
        self.filtered_indices
            .get(self.selected_ix)
            .and_then(|&ix| self.commands.get(ix))
            .and_then(|entry| match entry {
                PaletteEntry::BuiltIn(cmd) => Some(cmd.id),
                PaletteEntry::Extension(_) => None,
            })
    }

    /// Returns the ID of the currently highlighted command (built-in or extension), if any.
    pub fn highlighted_entry_id(&self) -> Option<String> {
        self.filtered_indices
            .get(self.selected_ix)
            .and_then(|&ix| self.commands.get(ix))
            .map(|entry| entry.id().to_string())
    }

    /// Returns the number of commands currently matching the filter query.
    pub fn filtered_count(&self) -> usize {
        self.filtered_indices.len()
    }

    fn on_filter_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let query = input.read(cx).value().to_string();
        self.filtered_indices = filter_entries(&query, &self.commands);
        self.visual_rows = build_palette_rows(&self.commands, &self.filtered_indices);
        self.selected_ix = self.first_enabled_filtered_ix().unwrap_or(0);
        self.list_state.reset(self.visual_rows.len());
        cx.notify();
    }

    fn visual_index_for_selection(&self) -> usize {
        self.visual_rows
            .iter()
            .position(|row| {
                matches!(
                    row,
                    PaletteRow::Command { filtered_ix, .. } if *filtered_ix == self.selected_ix
                )
            })
            .unwrap_or(0)
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.filtered_indices.len();
        if len == 0 {
            return;
        }
        let mut next = self.selected_ix;
        for _ in 0..len {
            next = step_selection(next, delta, len);
            if !self.is_filtered_ix_disabled(next) {
                self.selected_ix = next;
                let visual_ix = self.visual_index_for_selection();
                self.list_state.scroll_to_reveal_item(visual_ix);
                cx.notify();
                return;
            }
        }
    }

    fn confirm_at(&mut self, filtered_ix: usize, cx: &mut Context<Self>) {
        let Some(&cmd_ix) = self.filtered_indices.get(filtered_ix) else {
            return;
        };
        let Some(entry) = self.commands.get(cmd_ix) else {
            return;
        };
        if self.is_entry_disabled(entry) {
            return;
        }
        match entry {
            PaletteEntry::BuiltIn(cmd) => {
                let command_id = cmd.id;
                self.last_selected_command_id = Some(command_id);
                debug!(command_id, "Mock command palette item selected");
                cx.emit(CommandPaletteEvent::Selected { command_id });
            }
            PaletteEntry::Extension(cmd) => {
                let command_id = cmd.id.clone();
                debug!(command_id = %command_id, "Extension command palette item selected");
                cx.emit(CommandPaletteEvent::ExtensionSelected { command_id });
            }
        }
        cx.notify();
    }

    fn confirm_selected(&mut self, cx: &mut Context<Self>) {
        self.confirm_at(self.selected_ix, cx);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(CommandPaletteEvent::Closed);
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = event.keystroke.modifiers;
        let has_modifiers = mods.control || mods.alt || mods.platform || mods.function;
        if has_modifiers {
            return;
        }

        match event.keystroke.key.as_str() {
            "escape" => {
                self.cancel(cx);
                cx.stop_propagation();
            }
            "down" => {
                self.move_selection(1, cx);
                cx.stop_propagation();
            }
            "up" => {
                self.move_selection(-1, cx);
                cx.stop_propagation();
            }
            "enter" => {
                self.confirm_selected(cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(keys::COMMAND_PALETTE_TITLE)),
            )
            .child(with_tooltip(
                "command-palette-close-tip",
                t(keys::TOOLTIP_COMMAND_PALETTE_CLOSE),
                Button::new("command-palette-close-btn")
                    .accessibility_id("command-palette.close")
                    .accessibility_label(t(keys::TOOLTIP_COMMAND_PALETTE_CLOSE))
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel(cx);
                    })),
            ))
    }

    fn render_filter_input(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Input::new(&self.filter_input)
                    .accessibility_id("command-palette.filter-input")
                    .aria_label(t(keys::TOOLTIP_COMMAND_PALETTE_FILTER))
                    .prefix(
                        Icon::new(IconName::Search)
                            .size_4()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .appearance(false)
                    .p_0(),
            )
    }

    fn render_command_row(
        &self,
        filtered_ix: usize,
        entry: &PaletteEntry,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_disabled = self.is_entry_disabled(entry);
        let is_selected = !is_disabled && filtered_ix == self.selected_ix;
        let label: SharedString = entry.label().into();
        let id = entry.id();
        let row_id = SharedString::from(format!("command-palette-item-{id}"));
        let a11y_id = format!("command-palette.item.{id}");
        let icon = entry.icon();
        let kbd = entry.kbd();

        h_flex()
            .id(row_id)
            .test_support()
            .accessibility_id(a11y_id)
            .aria_label(label.clone())
            .w_full()
            .px_2p5()
            .py_2()
            .rounded(cx.theme().radius)
            .items_center()
            .justify_between()
            .gap_3()
            .when(is_disabled, |row| {
                row.opacity(0.45)
                    .cursor_default()
                    .text_color(cx.theme().muted_foreground)
            })
            .when(!is_disabled, |row| {
                row.cursor_pointer()
                    .when(is_selected, |row| {
                        row.bg(cx.theme().list_active)
                            .text_color(cx.theme().foreground)
                    })
                    .when(!is_selected, |row| {
                        row.text_color(cx.theme().popover_foreground)
                            .hover(|s| s.bg(cx.theme().list_hover))
                    })
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.selected_ix != filtered_ix {
                            this.selected_ix = filtered_ix;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_at(filtered_ix, cx);
                    }))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2p5()
                    .child(Icon::new(icon).size_4().text_color(if is_selected {
                        cx.theme().primary
                    } else {
                        cx.theme().muted_foreground
                    }))
                    .child(div().text_sm().truncate().child(label)),
            )
            .when_some(kbd, |row, kbd| row.child(kbd))
    }

    fn render_virtual_palette_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(&row) = self.visual_rows.get(ix) else {
            return div().into_any_element();
        };
        let is_first = ix == 0;
        let is_last = ix + 1 == self.visual_rows.len();
        let inner = match row {
            PaletteRow::Heading {
                heading_key,
                has_prev,
            } => div()
                .px_2p5()
                .when(has_prev, |el| el.pt_2p5())
                .when(!has_prev, |el| el.pt_1())
                .pb_1()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child(t(heading_key))
                .into_any_element(),
            PaletteRow::Divider => div()
                .h(px(1.))
                .mx_2()
                .my_1p5()
                .bg(cx.theme().border)
                .into_any_element(),
            PaletteRow::Command {
                filtered_ix,
                cmd_ix,
            } => match self.commands.get(cmd_ix) {
                Some(entry) => self
                    .render_command_row(filtered_ix, entry, cx)
                    .into_any_element(),
                None => div().into_any_element(),
            },
        };
        div()
            .w_full()
            .px_1p5()
            .when(is_first, |el| el.pt_1p5())
            .pb(if is_last { px(6.) } else { px(2.) })
            .child(inner)
            .into_any_element()
    }

    fn render_command_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.filtered_indices.is_empty() {
            return div()
                .id("command-palette-empty")
                .accessibility_id("command-palette.empty")
                .px_4()
                .py_8()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::COMMAND_PALETTE_EMPTY))
                .into_any_element();
        }

        let list_h = (self.visual_rows.len() as f32 * 36.0 + 12.0).clamp(52.0, LIST_MAX_HEIGHT_PX);
        let view = cx.entity().clone();
        div()
            .id("command-palette-list")
            .accessibility_id("command-palette.list")
            .relative()
            .w_full()
            .h(px(list_h))
            .child(
                list(self.list_state.clone(), move |ix, _window, cx| {
                    view.update(cx, |this, cx| this.render_virtual_palette_row(ix, cx))
                })
                .size_full(),
            )
            .vertical_scrollbar(&self.list_state)
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = |keys_label: &'static str, text: String| {
            h_flex()
                .items_center()
                .gap_1()
                .child(Kbd::label(keys_label))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(text),
                )
        };

        h_flex()
            .px_3()
            .py_1p5()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .items_center()
            .gap_4()
            .child(hint("↑↓", t(keys::COMMAND_PALETTE_FOOTER_NAVIGATE)))
            .child(hint("↵", t(keys::COMMAND_PALETTE_FOOTER_SELECT)))
            .child(hint("Esc", t(keys::COMMAND_PALETTE_FOOTER_CLOSE)))
    }
}

impl Render for CommandPaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_w = f32::from(window.viewport_size().width);
        let panel_w = PANEL_WIDTH_PX.min((viewport_w - 32.0).max(280.0));

        div()
            .id("command-palette-overlay")
            .accessibility_id("command-palette.overlay")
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
                    .id("command-palette-panel")
                    .test_support()
                    .accessibility_id("command-palette.panel")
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
                    .child(self.render_filter_input(cx))
                    .child(self.render_command_list(cx))
                    .child(self.render_footer(cx)),
            )
    }
}
