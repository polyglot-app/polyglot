### Polyglot Desktop Studio UI Strings (ICU MessageFormat v2)

# Native Application Menu
menu-app-name = Polyglot

menu-settings = Settings…

menu-services = Services

menu-hide-app = Hide Polyglot

menu-hide-others = Hide Others

menu-show-all = Show All

menu-quit = Quit Polyglot

menu-file = File

menu-new-sample-project = New Sample Project

menu-open-project = Open Project…

menu-close-project-tab = Close Project Tab

menu-edit = Edit

menu-undo = Undo

menu-redo = Redo

menu-cut = Cut

menu-copy = Copy

menu-paste = Paste

menu-select-all = Select All

menu-project = Project

menu-build-all-targets = Build All Targets

menu-next-project-tab = Next Project Tab

menu-prev-project-tab = Previous Project Tab

menu-view = View

menu-view-diagnostics = Diagnostics & Warnings

menu-view-ai-assistant = AI Assistant

menu-window = Window

menu-minimize = Minimize

menu-zoom = Zoom

# Compile Status Indicators
status-no-project = No project

status-up-to-date = Up to date

status-dirty = Dirty (pending compile)

status-compiling = Compiling...

status-warnings = { NUMBER($count) ->
    [one] { NUMBER($count) } warning
   *[other] { NUMBER($count) } warnings
}

status-errors = { NUMBER($count) ->
    [one] { NUMBER($count) } error
   *[other] { NUMBER($count) } errors
}

# Project & Output Sidebar Tree
tree-no-project = No project loaded

tree-locale-source = { $locale } (source)

tree-output-heading = Output

output-group-apple = Apple

output-group-android = Android

output-group-flutter = Flutter

output-group-fluent = Fluent

output-group-rust = Rust

output-group-icu = ICU

output-group-csv = CSV

output-group-tsv = TSV

output-group-gettext = Gettext

# Tabs, Editor, Empty State & Status Bar
tab-project-label = { $name } ({ $locale })

editor-placeholder-open = // Open a project folder containing polyglot.toml to begin.

editor-placeholder-output = // Compiled output will appear here.

editor-read-error = // Unable to read { $path }: { $error }

editor-no-file = No file selected

editor-empty-heading = Open a Polyglot project or create a sample workspace

editor-empty-open-btn = Open Project Folder

editor-empty-sample-btn = Load Sample Project

status-read-only = Read-only

status-output-summary = { $targets } targets · { $files } outputs

# Syntax Highlighter Language Labels
lang-fluent = Fluent

lang-icu-mf2 = ICU MF2

lang-toml = TOML

lang-json = JSON

lang-xml = XML

lang-apple-strings = Apple Strings

lang-gettext-po = Gettext PO

lang-csv = CSV

lang-tsv = TSV

lang-rust = Rust

lang-plain-text = Plain Text

# Target Format Display Names
target-format-fluent = Fluent (.ftl)

target-format-rust-keys = Rust Keys (.rs)

target-format-apple-xcstrings = Apple String Catalog (.xcstrings)

target-format-apple-strings = Apple Strings (.strings/.stringsdict)

target-format-android-xml = Android XML (strings.xml)

target-format-flutter-arb = Flutter ARB (.arb)

target-format-csv = CSV (.csv)

target-format-tsv = TSV (.tsv)

target-format-icu-v1 = ICU MessageFormat v1

target-format-icu-v2 = ICU MessageFormat v2

target-format-gettext-po = GNU gettext (.po)

# Source Format Display Names
source-format-icu-v2 = ICU MessageFormat v2 (.mf2)

source-format-fluent = Project Fluent (.ftl)

# Open Project & New Sample Project Dialogs
dialog-select-folder = Select Folder

dialog-open-error-title = Unable to Open Project

dialog-open-error-missing-config = No polyglot.toml found in '{ $dir }'. Select an existing Polyglot project folder or run 'polyglot init' first.

dialog-sample-title = New Sample Project

dialog-sample-subtitle = Choose the source catalog format for the sample workspace:

dialog-sample-mf2-title = ICU MessageFormat v2 (.mf2)

dialog-sample-default-badge = Default

dialog-sample-mf2-desc = Unicode MF2 messages in human-editable .mf2 files (.input, .match, # comments).

dialog-sample-mf2-btn = Create MF2 Sample

dialog-sample-fluent-title = Project Fluent (.ftl)

dialog-sample-fluent-desc = Fluent messages, -terms, attributes, and selectors.

dialog-sample-fluent-btn = Create Fluent Sample

# Settings Dialog & Themes
dialog-settings-title = Settings

settings-appearance-heading = Appearance Mode

settings-palette-heading = Color Palette (Dark & Light)

settings-palette-variants = { $dark } / { $light }

theme-system-label = System

theme-light-label = Light

theme-dark-label = Dark

theme-system-desc = Follow macOS / OS appearance automatically.

theme-light-desc = Always use the light color theme.

theme-dark-desc = Always use the dark color theme.

palette-tokyo-night = Tokyo Night

palette-catppuccin = Catppuccin

palette-one = One Dark / Light

palette-github = GitHub

palette-solarized = Solarized

palette-gruvbox = Gruvbox

palette-rose-pine = Rosé Pine

palette-nord = Nord

palette-ayu = Ayu Mirage / Light

palette-everforest = Everforest

# Diagnostics & Warnings Panel
diagnostics-heading = DIAGNOSTICS & WARNINGS

diagnostics-empty = No warnings or errors.

diagnostics-error-count = { NUMBER($count) ->
    [one] { NUMBER($count) } error
   *[other] { NUMBER($count) } errors
}

diagnostics-warning-count = { NUMBER($count) ->
    [one] { NUMBER($count) } warning
   *[other] { NUMBER($count) } warnings
}

# AI Translation Assistant Sidebar
ai-chat-heading = AI TRANSLATION

ai-chat-mock-badge = Mock

ai-chat-clear-btn = Clear

ai-chat-welcome = Select a provider below and ask to translate missing keys, add a new locale, or review ICU MF2 / Fluent plurals and placeholders.

ai-chat-author-you = You

ai-chat-quick-prompts-label = Quick prompts

ai-chat-quick-prompt-1 = Translate missing keys to Spanish

ai-chat-quick-prompt-2 = Review plural & placeholder syntax

ai-chat-quick-prompt-3 = Add a French (fr) locale draft

ai-chat-input-placeholder = Ask to translate keys, add a locale, or fix plurals…

ai-chat-provider-placeholder = Provider

ai-chat-send-btn = Send

ai-provider-codex = Codex

ai-provider-claude = Claude

ai-provider-antigravity = Antigravity

ai-provider-openrouter = OpenRouter

ai-provider-gemini = Gemini

ai-provider-ollama = Ollama (Local)

ai-chat-context-project = Context: { $file } ({ $format }, locales: { $locales }).

ai-chat-context-no-locales = none

ai-chat-context-no-project = No project is open yet — open or load a sample project to attach locale files as context.

ai-chat-mock-reply = [{ $provider } mock] Ready to assist with: "{ $prompt }" — { $context } Provider integration is mocked here; once wired to { $provider }, translation drafts will preserve variables, plural selectors, and target compatibility.

