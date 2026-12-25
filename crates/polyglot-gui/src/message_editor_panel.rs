//! Docked split panel for side-by-side message editing and live previewing across locales
//! with interactive variable experimentation.

use crate::i18n::{keys, t, tf};
use crate::{MessageStatusBadge, PanelTitleBar, status_chip, text_tooltip, with_tooltip};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListState,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, list, px,
};
use polyglot_lib::{
    MessagePreviewSnapshot, MessageVariableSpec, PreviewLocaleEntry, PreviewLocaleStatus,
    PreviewMessageDiagnostic, Severity, TargetConfig, VariableKind,
    check_single_message_for_preview, find_pattern_by_key, hash_pattern, render_message_key,
};
use std::collections::{BTreeMap, HashSet};
#[cfg(feature = "spellcheck")]
use std::rc::Rc;
use std::sync::{Arc, RwLock};

const SCHEMA_MAX_HEIGHT_PX: f32 = 220.0;
const LIST_OVERDRAW_PX: f32 = 300.0;

/// Background AI translation phase for a message in [`MessageEditorPanel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageTranslationPhase {
    /// Waiting on the single-call LLM response from `provider_label` / `model_name`.
    Translating {
        /// Human-friendly provider label (e.g. `"Anthropic"`, `"Ollama (Local)"`).
        provider_label: String,
        /// Selected model name (e.g. `"claude-3-5-haiku"`).
        model_name: String,
    },
    /// Writing extracted target translations to Automerge, SQLite and disk and triggering compile.
    Saving,
}

/// Snapshot of pre-AI-translation target values enabling one-click Undo in the header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoAiTranslation {
    /// Optional target project index.
    pub project_ix: Option<usize>,
    /// Message key whose target locales were translated.
    pub key: String,
    /// Pre-translation `(locale, Option<raw_value>)` pairs (`None` means previously missing).
    pub previous_targets: Vec<(String, Option<String>)>,
}

/// Events emitted by [`MessageEditorPanel`] to [`crate::PolyglotStudio`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageEditorPanelEvent {
    /// Emitted when the user requests closing the editor panel.
    Closed,
    /// Emitted when the user requests opening the History sidebar filtered to this message.
    ShowMessageHistory {
        /// Optional target project index when opened from a workspace summary.
        project_ix: Option<usize>,
        /// Message key being inspected.
        key: String,
        /// Optional locale tag when invoked from a specific locale row.
        locale: Option<String>,
    },
    /// Emitted when the user accepts an identical-to-source target translation as translated
    /// (or revokes it back to untranslated) from a target locale row's context menu.
    SetApprovedIdentical {
        /// Optional target project index when opened from a workspace summary.
        project_ix: Option<usize>,
        /// Message key (or `msg.attr`) being updated.
        key: String,
        /// Target locale tag.
        locale: String,
        /// `true` to accept as translated, `false` to mark as untranslated.
        approved: bool,
    },
    /// Emitted when the user marks a stale ("Needs update") target translation as up to date.
    MarkUpToDate {
        /// Optional target project index when opened from a workspace summary.
        project_ix: Option<usize>,
        /// Message key (or `msg.attr`) being updated.
        key: String,
        /// Target locale tag.
        locale: String,
    },
    /// Emitted when the user chooses "Go to message" from a locale row's context menu to open
    /// that locale's `.mf2` file in the File Editor at the message declaration line.
    GoToMessageInFile {
        /// Optional target project index when opened from a workspace summary.
        project_ix: Option<usize>,
        /// Message key (or `msg.attr`) to jump to.
        key: String,
        /// Locale tag whose file should be opened.
        locale: String,
    },
    /// Emitted when the user saves or clears a locale-specific note from inline note editing.
    SaveLocaleNote {
        /// Optional target project index when opened from a workspace summary.
        project_ix: Option<usize>,
        /// Message key being annotated.
        key: String,
        /// Locale tag whose note was updated.
        locale: String,
        /// New note text (empty / whitespace deletes the note).
        body: String,
    },
    /// Emitted when the user clicks Save to persist edited locale values and recompile.
    SaveLocaleEdits {
        /// Optional target project index when opened from a workspace summary.
        project_ix: Option<usize>,
        /// Message key (or `msg.attr` for attributed messages) being edited.
        key: String,
        /// Edited `(locale, raw_value)` pairs to write to disk and recompile.
        edits: Vec<(String, String)>,
    },
    /// Emitted when the user clicks Previous (carrying any unsaved edits to auto-save first).
    PreviousMessage {
        /// Optional target project index of the current message.
        project_ix: Option<usize>,
        /// Current message key being navigated away from.
        key: String,
        /// Unsaved `(locale, raw_value)` pairs to auto-save before moving back.
        edits: Vec<(String, String)>,
    },
    /// Emitted when the user clicks Next (carrying any unsaved edits to auto-save first).
    NextMessage {
        /// Optional target project index of the current message.
        project_ix: Option<usize>,
        /// Current message key being navigated away from.
        key: String,
        /// Unsaved `(locale, raw_value)` pairs to auto-save before advancing.
        edits: Vec<(String, String)>,
    },
    /// Emitted when the user triggers manual background translation from the context menu.
    TranslateTargets {
        /// Optional target project index.
        project_ix: Option<usize>,
        /// Message key to translate.
        key: String,
        /// Target BCP 47 locale tags to translate (all targets or a single chosen target).
        target_locales: Vec<String>,
        /// Unsaved `(locale, raw_value)` edits to persist before starting translation.
        pending_edits: Vec<(String, String)>,
    },
    /// Emitted when the user clicks Cancel during an in-flight background AI translation.
    CancelTranslation,
    /// Emitted when the user clicks Undo in the header to revert AI-generated target translations.
    UndoTranslation {
        /// Optional target project index.
        project_ix: Option<usize>,
        /// Message key to restore.
        key: String,
        /// Pre-translation `(locale, Option<raw_value>)` pairs to restore.
        previous_targets: Vec<(String, Option<String>)>,
    },
}

struct VariableField {
    spec: MessageVariableSpec,
    input: Entity<InputState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum MessageEditMode {
    #[default]
    Message,
    Note,
}

/// Docked editor split panel showing live-formatted previews of a message across all locales
/// with click-to-edit inline value editing, instant single-message compiler checks, explicit
/// Save, unsaved-change tracking and Next message navigation.
pub struct MessageEditorPanel {
    focus_handle: FocusHandle,
    project_ix: Option<usize>,
    snapshot: Option<MessagePreviewSnapshot>,
    targets: Vec<TargetConfig>,
    locale_filters: Vec<String>,
    visible_locale_indices: Vec<usize>,
    has_prev_message: bool,
    has_next_message: bool,
    empty_filter_notice: bool,
    schema_expanded: bool,
    values: BTreeMap<String, String>,
    var_fields: Vec<VariableField>,
    list_state: ListState,
    editing_locale: Option<String>,
    editing_mode: MessageEditMode,
    edit_input: Option<Entity<TextareaState>>,
    edit_sub: Option<Subscription>,
    locale_notes: BTreeMap<String, String>,
    expanded_note_locales: HashSet<String>,
    saved_values: BTreeMap<String, Option<String>>,
    saved_entries: BTreeMap<String, PreviewLocaleEntry>,
    dirty_locales: BTreeMap<String, String>,
    edit_diagnostic: Option<PreviewMessageDiagnostic>,
    ai_available: bool,
    auto_translate_enabled: bool,
    translation_state: Option<(Option<usize>, String, MessageTranslationPhase)>,
    undo_ai_translation: Option<UndoAiTranslation>,
    translation_error: Option<String>,
    translation_notice: Option<String>,
    spellcheck_enabled: bool,
    protected_terms: Arc<Vec<String>>,
    learned_words: Arc<RwLock<HashSet<String>>>,
    #[cfg(feature = "spellcheck")]
    spell_backend: Rc<polyglot_spellcheck::OsSpellChecker>,
    #[cfg(feature = "spellcheck")]
    on_learn_word: Option<crate::spellcheck::LearnWordCallback>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MessageEditorPanelEvent> for MessageEditorPanel {}

impl Focusable for MessageEditorPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MessageEditorPanel {
    /// Creates an empty [`MessageEditorPanel`] ready to be populated via [`Self::open`].
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            project_ix: None,
            snapshot: None,
            targets: Vec::new(),
            locale_filters: Vec::new(),
            visible_locale_indices: Vec::new(),
            has_prev_message: false,
            has_next_message: false,
            empty_filter_notice: false,
            schema_expanded: false,
            values: BTreeMap::new(),
            var_fields: Vec::new(),
            list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX)),
            editing_locale: None,
            editing_mode: MessageEditMode::Message,
            edit_input: None,
            edit_sub: None,
            locale_notes: BTreeMap::new(),
            expanded_note_locales: HashSet::new(),
            saved_values: BTreeMap::new(),
            saved_entries: BTreeMap::new(),
            dirty_locales: BTreeMap::new(),
            edit_diagnostic: None,
            ai_available: false,
            auto_translate_enabled: false,
            translation_state: None,
            undo_ai_translation: None,
            translation_error: None,
            translation_notice: None,
            spellcheck_enabled: true,
            protected_terms: Arc::new(Vec::new()),
            learned_words: Arc::new(RwLock::new(HashSet::new())),
            #[cfg(feature = "spellcheck")]
            spell_backend: Rc::new(polyglot_spellcheck::OsSpellChecker::new()),
            #[cfg(feature = "spellcheck")]
            on_learn_word: None,
            _subscriptions: Vec::new(),
        }
    }

    /// Loads `snapshot` into the panel (defaulting `project_ix` to `None`), resets the schema form
    /// to collapsed with sensible defaults and focuses the panel.
    pub fn open(
        &mut self,
        snapshot: MessagePreviewSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_for_project_with_context(None, snapshot, Vec::new(), false, false, window, cx);
    }

    /// Loads `snapshot` for `project_ix` into the split panel.
    pub fn open_for_project(
        &mut self,
        project_ix: Option<usize>,
        snapshot: MessagePreviewSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_for_project_with_context(
            project_ix,
            snapshot,
            Vec::new(),
            false,
            false,
            window,
            cx,
        );
    }

    /// Loads `snapshot` for `project_ix` with target configs (for instant single-message checks)
    /// and whether previous/next messages exist for navigation.
    #[allow(clippy::too_many_arguments)]
    pub fn open_for_project_with_context(
        &mut self,
        project_ix: Option<usize>,
        snapshot: MessagePreviewSnapshot,
        targets: Vec<TargetConfig>,
        has_prev_message: bool,
        has_next_message: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_locale = None;
        self.editing_mode = MessageEditMode::Message;
        self.edit_input = None;
        self.edit_sub = None;
        self.edit_diagnostic = None;
        self.locale_notes.clear();
        self.expanded_note_locales.clear();
        self.undo_ai_translation = None;
        self.translation_error = None;
        self.translation_notice = None;
        self.dirty_locales.clear();
        self.saved_values = snapshot
            .locales
            .iter()
            .map(|e| (e.locale.clone(), e.raw_value.clone()))
            .collect();
        self.saved_entries = snapshot
            .locales
            .iter()
            .map(|e| (e.locale.clone(), e.clone()))
            .collect();
        self.project_ix = project_ix;
        self.targets = targets;
        self.has_prev_message = has_prev_message;
        self.has_next_message = has_next_message;
        self.empty_filter_notice = false;
        self.schema_expanded = false;
        self.values = snapshot.default_values();
        self.var_fields.clear();
        self._subscriptions.clear();

        for spec in &snapshot.variables {
            let var_name = spec.name.clone();
            let placeholder = tf(
                keys::PREVIEW_MODAL_VAR_PLACEHOLDER,
                &[("name", var_name.as_str().into())],
            );
            let default_val = spec.default_value.clone();
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                state.set_value(default_val, window, cx);
                state
            });
            let sub = cx.subscribe_in(
                &input,
                window,
                move |this, state, event: &InputEvent, _window, cx| {
                    this.on_var_input_change(&var_name, state, event, cx);
                },
            );
            self._subscriptions.push(sub);
            self.var_fields.push(VariableField {
                spec: spec.clone(),
                input,
            });
        }

        self.snapshot = Some(snapshot);
        self.recompute_visible_locales();
        self.list_state.reset(self.visible_locale_indices.len());
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Returns the locale tag currently in inline edit mode, if any.
    pub fn editing_locale(&self) -> Option<&str> {
        self.editing_locale.as_deref()
    }

    /// Returns the project index associated with the currently open message, if any.
    pub fn project_ix(&self) -> Option<usize> {
        self.project_ix
    }

    /// Returns whether there are unsaved message edits in the editor.
    pub fn has_unsaved_changes(&self) -> bool {
        !self.dirty_locales.is_empty()
    }

    /// Returns whether the currently edited message has a blocking compiler error.
    pub fn has_edit_error(&self) -> bool {
        self.edit_diagnostic
            .as_ref()
            .is_some_and(|d| d.severity == Severity::Error)
    }

    /// Returns the first most relevant compiler diagnostic (error or warning) for the active edit.
    pub fn edit_diagnostic(&self) -> Option<&PreviewMessageDiagnostic> {
        self.edit_diagnostic.as_ref()
    }

    /// Returns whether another message precedes the current one in the project or workspace.
    pub fn has_prev_message(&self) -> bool {
        self.has_prev_message
    }

    /// Returns whether another message follows the current one in the project or workspace.
    pub fn has_next_message(&self) -> bool {
        self.has_next_message
    }

    /// Returns whether the editor is currently displaying the empty-filter notice.
    pub fn is_empty_filter_notice(&self) -> bool {
        self.empty_filter_notice
    }

    /// Sets whether an AI provider/model is currently configured and available.
    pub fn set_ai_available(&mut self, available: bool, cx: &mut Context<Self>) {
        if self.ai_available != available {
            self.ai_available = available;
            cx.notify();
        }
    }

    /// Sets whether saving a modified source message will automatically trigger AI translation.
    pub fn set_auto_translate_enabled(&mut self, enabled: bool) {
        self.auto_translate_enabled = enabled;
    }

    /// Requests manual background AI translation for `target_locales` (all targets or a single
    /// target locale), even when auto-translate is disabled or the source was not edited.
    pub fn request_translate_targets(
        &mut self,
        target_locales: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ai_available || self.is_translating_current() || target_locales.is_empty() {
            return;
        }
        self.sync_active_input_state(window, cx);
        if self.has_edit_error() {
            return;
        }
        let pending_edits = if self.has_unsaved_changes() {
            self.take_unsaved_edits(window, cx)
        } else {
            Vec::new()
        };
        let Some(key) = self.snapshot.as_ref().map(|s| s.key.clone()) else {
            return;
        };
        cx.emit(MessageEditorPanelEvent::TranslateTargets {
            project_ix: self.project_ix,
            key,
            target_locales,
            pending_edits,
        });
        cx.notify();
    }

    /// Returns the active background translation phase for the currently displayed message, if any.
    pub fn current_translation_phase(&self) -> Option<&MessageTranslationPhase> {
        let (proj_ix, key, phase) = self.translation_state.as_ref()?;
        if *proj_ix == self.project_ix && self.current_key() == Some(key.as_str()) {
            Some(phase)
        } else {
            None
        }
    }

    /// Returns `true` when the currently displayed message is being AI-translated or saved.
    pub fn is_translating_current(&self) -> bool {
        self.current_translation_phase().is_some()
    }

    /// Updates the background translation phase for `(project_ix, key)`.
    pub fn set_translation_state(
        &mut self,
        state: Option<(Option<usize>, String, MessageTranslationPhase)>,
        cx: &mut Context<Self>,
    ) {
        self.translation_state = state;
        if self.is_translating_current()
            && let Some(editing) = self.editing_locale.clone()
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.source_locale != editing)
        {
            self.editing_locale = None;
            self.edit_input = None;
            self.edit_sub = None;
            self.edit_diagnostic = None;
        }
        cx.notify();
    }

    /// Sets or clears the one-click Undo payload for the most recent AI translation.
    pub fn set_undo_ai_translation(
        &mut self,
        undo: Option<UndoAiTranslation>,
        cx: &mut Context<Self>,
    ) {
        self.undo_ai_translation = undo;
        cx.notify();
    }

    /// Returns `true` when the header Undo button is available for the currently displayed message.
    pub fn can_undo_ai_translation(&self) -> bool {
        self.undo_ai_translation
            .as_ref()
            .is_some_and(|u| u.project_ix == self.project_ix && self.current_key() == Some(&u.key))
    }

    /// Sets or clears an inline background translation error message.
    pub fn set_translation_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.translation_error = error;
        cx.notify();
    }

    /// Returns the active background translation error message, if any.
    pub fn translation_error(&self) -> Option<&str> {
        self.translation_error.as_deref()
    }

    /// Sets or clears an inline informational background translation notice (e.g. cognate/identical target).
    pub fn set_translation_notice(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        self.translation_notice = notice;
        cx.notify();
    }

    /// Returns the active background translation informational notice, if any.
    pub fn translation_notice(&self) -> Option<&str> {
        self.translation_notice.as_deref()
    }

    /// Requests cancelling the currently running background AI translation.
    pub fn request_cancel_translation(&mut self, cx: &mut Context<Self>) {
        cx.emit(MessageEditorPanelEvent::CancelTranslation);
        cx.notify();
    }

    /// Requests reverting the most recent AI-generated target translations for this message.
    pub fn request_undo_translation(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.undo_ai_translation.take() else {
            return;
        };
        if undo.project_ix != self.project_ix || self.current_key() != Some(undo.key.as_str()) {
            return;
        }
        cx.emit(MessageEditorPanelEvent::UndoTranslation {
            project_ix: undo.project_ix,
            key: undo.key,
            previous_targets: undo.previous_targets,
        });
        cx.notify();
    }

    /// Refreshes the displayed snapshot in-place after a background AI translation or Undo,
    /// preserving variable experimentation values, schema state and locale filter.
    pub fn refresh_snapshot_preserving_state(
        &mut self,
        snapshot: MessagePreviewSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saved_values = snapshot
            .locales
            .iter()
            .map(|e| (e.locale.clone(), e.raw_value.clone()))
            .collect();
        self.saved_entries = snapshot
            .locales
            .iter()
            .map(|e| (e.locale.clone(), e.clone()))
            .collect();
        self.dirty_locales.clear();
        self.snapshot = Some(snapshot);
        self.recompute_visible_locales();
        self.sync_var_fields(window, cx);
        self.list_state.reset(self.visible_locale_indices.len());
        cx.notify();
    }

    /// Updates the active language filter(s) from the summary view.
    ///
    /// The source language is always kept visible alongside the filtered target locales (if any).
    pub fn set_locale_filters(
        &mut self,
        locale_filters: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locale_filters == locale_filters {
            return;
        }
        self.locale_filters = locale_filters;
        self.recompute_visible_locales();
        if let Some(editing) = self.editing_locale.clone()
            && self.locale_index(&editing).is_none()
        {
            self.sync_active_input_state(window, cx);
            self.editing_locale = None;
            self.edit_input = None;
            self.edit_sub = None;
            self.edit_diagnostic = None;
        }
        self.list_state.reset(self.visible_locale_indices.len());
        cx.notify();
    }

    fn recompute_visible_locales(&mut self) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            self.visible_locale_indices.clear();
            return;
        };
        self.visible_locale_indices = snapshot
            .locales
            .iter()
            .enumerate()
            .filter_map(|(ix, entry)| {
                if self.locale_filters.is_empty() {
                    Some(ix)
                } else {
                    (entry.is_source
                        || self
                            .locale_filters
                            .iter()
                            .any(|target| entry.locale.eq_ignore_ascii_case(target)))
                    .then_some(ix)
                }
            })
            .collect();
    }

    /// Updates navigation button availability and empty-filter state when summary filters change.
    pub fn set_navigation_state(
        &mut self,
        has_prev_message: bool,
        has_next_message: bool,
        empty_filter_notice: bool,
        cx: &mut Context<Self>,
    ) {
        self.has_prev_message = has_prev_message;
        self.has_next_message = has_next_message;
        self.empty_filter_notice = empty_filter_notice;
        if empty_filter_notice && !self.has_unsaved_changes() {
            self.editing_locale = None;
            self.edit_input = None;
            self.edit_sub = None;
            self.edit_diagnostic = None;
        }
        cx.notify();
    }

    /// Returns the current byte offset of the caret in the active inline editor, if any.
    pub fn edit_cursor_offset(&self, cx: &App) -> Option<usize> {
        self.edit_input.as_ref().map(|inp| inp.read(cx).cursor())
    }

    /// Updates spell-checking configuration (enable flag, project protected terms and learned words)
    /// and immediately applies it to any active inline locale editor.
    #[cfg(feature = "spellcheck")]
    pub fn configure_spellcheck(
        &mut self,
        enabled: bool,
        protected_terms: Arc<Vec<String>>,
        learned_words: Arc<RwLock<HashSet<String>>>,
        on_learn_word: Option<crate::spellcheck::LearnWordCallback>,
        cx: &mut Context<Self>,
    ) {
        self.spellcheck_enabled = enabled;
        self.protected_terms = protected_terms;
        self.learned_words = learned_words;
        self.on_learn_word = on_learn_word;
        self.apply_spellcheck_to_active_editor(cx);
    }

    /// Toggles spell checking on or off and immediately updates any active inline locale editor.
    pub fn set_spellcheck_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.spellcheck_enabled = enabled;
        #[cfg(feature = "spellcheck")]
        self.apply_spellcheck_to_active_editor(cx);
        cx.notify();
    }

    /// Returns whether spell checking is currently enabled on this message editor.
    pub fn is_spellcheck_enabled(&self) -> bool {
        self.spellcheck_enabled
    }

    #[cfg(feature = "spellcheck")]
    fn build_checker_for_locale(
        &self,
        locale: &str,
    ) -> Option<Rc<dyn gpui_kit::component::input::SpellChecker>> {
        if !self.spellcheck_enabled {
            return None;
        }
        let format = self.snapshot.as_ref()?.source_format;
        Some(Rc::new(crate::spellcheck::MessageSpellChecker::new(
            self.spell_backend.clone(),
            locale.to_string(),
            format,
            self.protected_terms.clone(),
            self.learned_words.clone(),
            self.on_learn_word.clone(),
        )))
    }

    #[cfg(feature = "spellcheck")]
    fn apply_spellcheck_to_active_editor(&self, cx: &mut Context<Self>) {
        let Some(locale) = self.editing_locale.as_deref() else {
            return;
        };
        let Some(input) = self.edit_input.as_ref() else {
            return;
        };
        let checker = self.build_checker_for_locale(locale);
        input.update(cx, |state, cx| {
            state.set_spell_checker(checker, cx);
        });
    }

    /// Updates the cached locale-specific notes for the currently open message key.
    pub fn set_locale_notes(&mut self, notes: BTreeMap<String, String>, cx: &mut Context<Self>) {
        self.locale_notes = notes;
        self.expanded_note_locales
            .retain(|loc| self.locale_notes.contains_key(loc));
        let count = self.visible_locale_indices.len();
        if count > 0 {
            self.list_state.remeasure_items(0..count);
        }
        cx.notify();
    }

    /// Returns the source [`SpanInfo`] of the currently open message in `locale`, if present.
    pub fn locale_span(&self, locale: &str) -> Option<polyglot_lib::SpanInfo> {
        let snap = self.snapshot.as_ref()?;
        let base_key = snap.key.split('.').next().unwrap_or(&snap.key);
        let entry = snap
            .locales
            .iter()
            .find(|e| e.locale.eq_ignore_ascii_case(locale))?;
        entry
            .resource
            .messages
            .get(&snap.key)
            .or_else(|| entry.resource.messages.get(base_key))
            .map(|m| m.span.clone())
    }

    /// Returns the cached note text for `locale`, if any.
    pub fn locale_note(&self, locale: &str) -> Option<&str> {
        self.locale_notes.get(locale).map(String::as_str)
    }

    /// Returns `true` when the inline editor is currently editing a message or locale note.
    pub fn is_editing(&self) -> bool {
        self.editing_locale.is_some()
    }

    /// Returns `true` when the inline editor is currently editing a locale note.
    pub fn is_editing_note(&self) -> bool {
        self.editing_locale.is_some() && self.editing_mode == MessageEditMode::Note
    }

    /// Returns `true` when the `<details>` note disclosure for `locale` is expanded.
    pub fn is_note_expanded(&self, locale: &str) -> bool {
        self.expanded_note_locales.contains(locale)
    }

    /// Deletes the cached note for `locale` and emits `SaveLocaleNote` with an empty body.
    pub fn delete_locale_note(&mut self, locale: &str, cx: &mut Context<Self>) {
        if self.editing_locale.as_deref() == Some(locale)
            && self.editing_mode == MessageEditMode::Note
        {
            self.editing_locale = None;
            self.editing_mode = MessageEditMode::Message;
            self.edit_input = None;
            self.edit_sub = None;
            self.edit_diagnostic = None;
        }
        self.locale_notes.remove(locale);
        self.expanded_note_locales.remove(locale);
        if let Some(ix) = self.locale_index(locale) {
            self.list_state.remeasure_items(ix..ix + 1);
        }
        if let Some(key) = self.snapshot.as_ref().map(|s| s.key.clone()) {
            cx.emit(MessageEditorPanelEvent::SaveLocaleNote {
                project_ix: self.project_ix,
                key,
                locale: locale.to_string(),
                body: String::new(),
            });
        }
        cx.notify();
    }

    /// Toggles the `<details>` note disclosure for `locale` and remeasures its row.
    pub fn toggle_note_expanded(&mut self, locale: &str, cx: &mut Context<Self>) {
        if !self.expanded_note_locales.remove(locale) {
            self.expanded_note_locales.insert(locale.to_string());
        }
        if let Some(ix) = self.locale_index(locale) {
            self.list_state.remeasure_items(ix..ix + 1);
        }
        cx.notify();
    }

    fn flush_or_guard_active_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing_mode == MessageEditMode::Note {
            self.save_editing(window, cx);
            return true;
        }
        self.sync_active_input_state(window, cx);
        if self.has_edit_error() {
            if let Some(ref input) = self.edit_input {
                input.read(cx).focus_handle(cx).focus(window, cx);
            }
            cx.notify();
            return false;
        }
        if self.has_unsaved_changes() {
            self.save_editing(window, cx);
        }
        true
    }

    /// Switches `locale` into inline note-editing mode, reusing the same `edit_input` textarea
    /// with a visual "Editing note" marker.
    pub fn start_editing_note(
        &mut self,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_locale.as_deref() == Some(locale)
            && self.editing_mode == MessageEditMode::Note
        {
            return;
        }
        if self.editing_locale.is_some() && !self.flush_or_guard_active_edit(window, cx) {
            return;
        }
        let prev_ix = self
            .editing_locale
            .as_deref()
            .and_then(|l| self.locale_index(l));
        let Some(entry_ix) = self.locale_index(locale) else {
            return;
        };
        let initial_note = self.locale_notes.get(locale).cloned().unwrap_or_default();
        let placeholder = tf(
            keys::MESSAGE_EDITOR_NOTE_PLACEHOLDER,
            &[("locale", locale.into())],
        );
        let end_offset = initial_note.len();
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).placeholder(placeholder);
            state.set_value(initial_note.clone(), window, cx);
            state.set_selected_range(end_offset..end_offset, cx);
            state
        });
        input.read(cx).focus_handle(cx).focus(window, cx);

        let loc_owned = locale.to_string();
        let sub = cx.subscribe_in(
            &input,
            window,
            move |this, state, event: &InputEvent, window, cx| {
                this.on_edit_input_change(&loc_owned, state, event, window, cx);
            },
        );
        self.editing_locale = Some(locale.to_string());
        self.editing_mode = MessageEditMode::Note;
        self.edit_input = Some(input);
        self.edit_sub = Some(sub);
        self.edit_diagnostic = None;
        if let Some(p) = prev_ix {
            self.list_state.remeasure_items(p..p + 1);
        }
        self.list_state.remeasure_items(entry_ix..entry_ix + 1);
        cx.notify();
    }

    /// Switches `locale` into inline value-only edit mode.
    ///
    /// When switching away from another actively edited locale:
    /// - If the previous edit has a compiler error, denies the focus change and keeps focus on the
    ///   active input so the user must fix or discard (`Escape`) the error first.
    /// - If the previous edit has no errors and has unsaved changes, auto-saves it first.
    pub fn start_editing_locale(
        &mut self,
        locale: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_locale.as_deref() == Some(locale)
            && self.editing_mode == MessageEditMode::Message
        {
            return;
        }
        if self.editing_locale.is_some() && self.editing_mode == MessageEditMode::Note {
            self.save_editing(window, cx);
        }
        let target_is_source = self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.source_locale == locale);
        if !target_is_source && self.is_translating_current() {
            return;
        }
        if let Some(prev_locale) = self.editing_locale.clone() {
            self.sync_active_input_state(window, cx);
            if self.has_edit_error() {
                if let Some(ref input) = self.edit_input {
                    input.read(cx).focus_handle(cx).focus(window, cx);
                }
                cx.notify();
                return;
            }
            let prev_is_source = self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.source_locale == prev_locale);
            let was_dirty = self.has_unsaved_changes();
            if was_dirty {
                self.save_editing(window, cx);
                if prev_is_source && self.auto_translate_enabled && !target_is_source {
                    return;
                }
            }
        }
        let prev_ix = self
            .editing_locale
            .as_deref()
            .and_then(|l| self.locale_index(l));
        let Some(entry_ix) = self.locale_index(locale) else {
            return;
        };
        let initial_value = self
            .snapshot
            .as_ref()
            .and_then(|s| s.locales.iter().find(|e| e.locale == locale))
            .and_then(|e| e.raw_value.clone())
            .unwrap_or_default();
        let placeholder = tf(keys::PREVIEW_EDIT_PLACEHOLDER, &[("locale", locale.into())]);
        let end_offset = initial_value.len();
        #[cfg(feature = "spellcheck")]
        let checker = self.build_checker_for_locale(locale);
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).placeholder(placeholder);
            #[cfg(feature = "spellcheck")]
            state.set_spell_checker(checker, cx);
            state.set_value(initial_value.clone(), window, cx);
            state.set_selected_range(end_offset..end_offset, cx);
            state
        });
        input.read(cx).focus_handle(cx).focus(window, cx);

        let loc_owned = locale.to_string();
        let sub = cx.subscribe_in(
            &input,
            window,
            move |this, state, event: &InputEvent, window, cx| {
                this.on_edit_input_change(&loc_owned, state, event, window, cx);
            },
        );
        self.editing_locale = Some(locale.to_string());
        self.editing_mode = MessageEditMode::Message;
        self.edit_input = Some(input);
        self.edit_sub = Some(sub);
        self.edit_diagnostic = self
            .run_single_message_check(locale, &initial_value)
            .diagnostic;
        if let Some(p) = prev_ix {
            self.list_state.remeasure_items(p..p + 1);
        }
        self.list_state.remeasure_items(entry_ix..entry_ix + 1);
        cx.notify();
    }

    /// Discards unsaved changes for the active inline editor, exits edit mode and returns focus
    /// to the panel (e.g. on Escape).
    pub fn cancel_inline_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(locale) = self.editing_locale.take() else {
            return;
        };
        let was_note = self.editing_mode == MessageEditMode::Note;
        self.editing_mode = MessageEditMode::Message;
        let prev_ix = self.locale_index(&locale);
        let mut restored = false;
        if !was_note {
            self.dirty_locales.remove(&locale);
            if let Some(saved) = self.saved_entries.get(&locale).cloned()
                && let Some(snapshot) = self.snapshot.as_mut()
                && let Some(entry) = snapshot.locales.iter_mut().find(|e| e.locale == locale)
            {
                let was_source = entry.is_source;
                *entry = saved;
                if was_source {
                    reclassify_target_statuses(snapshot);
                }
                snapshot.refresh_variables();
                restored = true;
            }
        }
        self.edit_input = None;
        self.edit_sub = None;
        self.edit_diagnostic = None;
        if restored {
            self.sync_var_fields(window, cx);
        }
        if let Some(p) = prev_ix {
            self.list_state.remeasure_items(p..p + 1);
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Saves all unsaved message edits (when there are no compiler errors), exits edit mode
    /// and emits [`MessageEditorPanelEvent::SaveLocaleEdits`].
    pub fn save_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_mode == MessageEditMode::Note {
            let Some(locale) = self.editing_locale.take() else {
                return;
            };
            self.editing_mode = MessageEditMode::Message;
            let body = self
                .edit_input
                .take()
                .map(|inp| inp.read(cx).value().to_string())
                .unwrap_or_default();
            self.edit_sub = None;
            self.edit_diagnostic = None;
            let trimmed = body.trim();
            if trimmed.is_empty() {
                self.locale_notes.remove(&locale);
                self.expanded_note_locales.remove(&locale);
            } else {
                self.locale_notes.insert(locale.clone(), body.clone());
                self.expanded_note_locales.insert(locale.clone());
            }
            if let Some(ix) = self.locale_index(&locale) {
                self.list_state.remeasure_items(ix..ix + 1);
            }
            if let Some(key) = self.snapshot.as_ref().map(|s| s.key.clone()) {
                cx.emit(MessageEditorPanelEvent::SaveLocaleNote {
                    project_ix: self.project_ix,
                    key,
                    locale,
                    body,
                });
            }
            self.focus_handle.focus(window, cx);
            cx.notify();
            return;
        }
        self.sync_active_input_state(window, cx);
        if self.has_edit_error() {
            return;
        }
        let edits = self.take_unsaved_edits(window, cx);
        if !edits.is_empty()
            && let Some(key) = self.snapshot.as_ref().map(|s| s.key.clone())
        {
            cx.emit(MessageEditorPanelEvent::SaveLocaleEdits {
                project_ix: self.project_ix,
                key,
                edits,
            });
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Auto-saves any unsaved edits (when error-free) and requests moving to the previous message.
    pub fn request_prev_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_active_input_state(window, cx);
        if !self.has_prev_message || self.has_edit_error() {
            return;
        }
        let Some(key) = self.snapshot.as_ref().map(|s| s.key.clone()) else {
            return;
        };
        let edits = self.take_unsaved_edits(window, cx);
        self.undo_ai_translation = None;
        self.translation_error = None;
        self.translation_notice = None;
        cx.emit(MessageEditorPanelEvent::PreviousMessage {
            project_ix: self.project_ix,
            key,
            edits,
        });
        cx.notify();
    }

    /// Auto-saves any unsaved edits (when error-free) and requests advancing to the next message.
    pub fn request_next_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_active_input_state(window, cx);
        if !self.has_next_message || self.has_edit_error() {
            return;
        }
        let Some(key) = self.snapshot.as_ref().map(|s| s.key.clone()) else {
            return;
        };
        let edits = self.take_unsaved_edits(window, cx);
        self.undo_ai_translation = None;
        self.translation_error = None;
        self.translation_notice = None;
        cx.emit(MessageEditorPanelEvent::NextMessage {
            project_ix: self.project_ix,
            key,
            edits,
        });
        cx.notify();
    }

    /// Extracts all unsaved `(locale, raw_value)` edits, marks them saved and exits inline edit mode.
    pub fn take_unsaved_edits(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(String, String)> {
        self.sync_active_input_state(window, cx);
        let edits: Vec<(String, String)> = self
            .dirty_locales
            .iter()
            .map(|(loc, val)| (loc.clone(), val.clone()))
            .collect();
        for (loc, val) in &edits {
            self.saved_values.insert(loc.clone(), Some(val.clone()));
            if let Some(entry) = self
                .snapshot
                .as_ref()
                .and_then(|s| s.locales.iter().find(|e| &e.locale == loc))
            {
                self.saved_entries.insert(loc.clone(), entry.clone());
            }
        }
        self.dirty_locales.clear();
        let prev_ix = self
            .editing_locale
            .as_deref()
            .and_then(|l| self.locale_index(l));
        self.editing_locale = None;
        self.editing_mode = MessageEditMode::Message;
        self.edit_input = None;
        self.edit_sub = None;
        self.edit_diagnostic = None;
        self.locale_notes.clear();
        self.expanded_note_locales.clear();
        if let Some(p) = prev_ix {
            self.list_state.remeasure_items(p..p + 1);
        }
        edits
    }

    /// Discards all unsaved edits and exits inline edit mode.
    pub fn discard_unsaved_changes(&mut self, cx: &mut Context<Self>) {
        self.dirty_locales.clear();
        self.editing_locale = None;
        self.editing_mode = MessageEditMode::Message;
        self.edit_input = None;
        self.edit_sub = None;
        self.edit_diagnostic = None;
        self.locale_notes.clear();
        self.expanded_note_locales.clear();
        cx.notify();
    }

    /// Updates the currently edited locale's value programmatically (used by tests).
    pub fn set_editing_value(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ref input) = self.edit_input {
            input.update(cx, |state, cx| {
                state.set_value(value.clone(), window, cx);
            });
        }
        if let Some(locale) = self.editing_locale.clone() {
            self.apply_inline_edit_value(&locale, value, window, cx);
            cx.notify();
        }
    }

    fn sync_active_input_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_mode == MessageEditMode::Note {
            return;
        }
        if let (Some(locale), Some(input)) = (self.editing_locale.clone(), self.edit_input.as_ref())
        {
            let current = input.read(cx).value().to_string();
            let stored = self
                .snapshot
                .as_ref()
                .and_then(|s| s.locales.iter().find(|e| e.locale == locale))
                .and_then(|e| e.raw_value.as_deref())
                .unwrap_or("");
            if current != stored {
                self.apply_inline_edit_value(&locale, current, window, cx);
            }
        }
    }

    fn locale_index(&self, locale: &str) -> Option<usize> {
        let snapshot = self.snapshot.as_ref()?;
        self.visible_locale_indices.iter().position(|&real_ix| {
            snapshot
                .locales
                .get(real_ix)
                .is_some_and(|e| e.locale == locale)
        })
    }

    fn run_single_message_check(
        &self,
        locale: &str,
        raw_value: &str,
    ) -> polyglot_lib::SingleMessageCheckResult {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return polyglot_lib::SingleMessageCheckResult {
                resource: None,
                diagnostic: None,
            };
        };
        let existing_res = snapshot
            .locales
            .iter()
            .find(|e| e.locale == locale)
            .map(|e| &e.resource);
        let source_res = snapshot
            .locales
            .iter()
            .find(|e| e.is_source)
            .map(|e| &e.resource);
        check_single_message_for_preview(
            snapshot.source_format,
            &snapshot.source_locale,
            locale,
            &snapshot.key,
            raw_value,
            existing_res,
            source_res,
            &self.targets,
        )
    }

    fn apply_inline_edit_value(
        &mut self,
        locale: &str,
        next: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let check = self.run_single_message_check(locale, &next);
        let Some(snapshot) = self.snapshot.as_mut() else {
            return false;
        };
        let key = snapshot.key.clone();
        let source_hash = snapshot
            .locales
            .iter()
            .find(|e| e.is_source)
            .and_then(|e| find_pattern_by_key(&e.resource, &key))
            .map(hash_pattern);

        let is_protected = snapshot.is_protected;
        let Some(entry) = snapshot.locales.iter_mut().find(|e| e.locale == locale) else {
            return false;
        };
        entry.raw_value = Some(next.clone());
        self.edit_diagnostic = check.diagnostic;

        let mut parsed_ok = false;
        if let Some(parsed_res) = check.resource {
            for (mid, msg) in parsed_res.messages {
                entry.resource.messages.insert(mid, msg);
            }
            let edited_is_source = entry.is_source;
            if !entry.is_source {
                entry.status = classify_edited_preview_status(
                    &entry.resource,
                    &key,
                    &next,
                    source_hash,
                    is_protected,
                    entry.is_identical,
                    false,
                );
            }
            if edited_is_source {
                reclassify_target_statuses(snapshot);
            }
            snapshot.refresh_variables();
            parsed_ok = true;
        }

        let original = self
            .saved_values
            .get(locale)
            .and_then(|v| v.as_deref())
            .unwrap_or("");
        if next == original {
            self.dirty_locales.remove(locale);
        } else {
            self.dirty_locales.insert(locale.to_string(), next);
            self.undo_ai_translation = None;
            self.translation_error = None;
            self.translation_notice = None;
        }

        if parsed_ok {
            self.sync_var_fields(window, cx);
        }
        true
    }

    fn sync_var_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(new_specs) = self.snapshot.as_ref().map(|s| s.variables.clone()) else {
            return;
        };
        if self.var_fields.len() == new_specs.len()
            && self
                .var_fields
                .iter()
                .zip(&new_specs)
                .all(|(field, spec)| field.spec == *spec)
        {
            return;
        }

        let mut next_values = BTreeMap::new();
        for spec in &new_specs {
            let val = self
                .values
                .get(&spec.name)
                .cloned()
                .unwrap_or_else(|| spec.default_value.clone());
            next_values.insert(spec.name.clone(), val);
        }
        self.values = next_values;
        self.var_fields.clear();
        self._subscriptions.clear();

        for spec in &new_specs {
            let var_name = spec.name.clone();
            let placeholder = tf(
                keys::PREVIEW_MODAL_VAR_PLACEHOLDER,
                &[("name", var_name.as_str().into())],
            );
            let current_val = self
                .values
                .get(&var_name)
                .cloned()
                .unwrap_or_else(|| spec.default_value.clone());
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                state.set_value(current_val, window, cx);
                state
            });
            let sub = cx.subscribe_in(
                &input,
                window,
                move |this, state, event: &InputEvent, _window, cx| {
                    this.on_var_input_change(&var_name, state, event, cx);
                },
            );
            self._subscriptions.push(sub);
            self.var_fields.push(VariableField {
                spec: spec.clone(),
                input,
            });
        }
    }

    fn on_edit_input_change(
        &mut self,
        locale: &str,
        state: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) || self.editing_mode == MessageEditMode::Note {
            return;
        }
        let next = state.read(cx).value().to_string();
        if !self.apply_inline_edit_value(locale, next, window, cx) {
            return;
        }
        cx.notify();
    }

    /// Returns whether the collapsible variable schema form is currently expanded.
    pub fn is_schema_expanded(&self) -> bool {
        self.schema_expanded
    }

    /// Toggles the collapsible variable schema form.
    pub fn toggle_schema(&mut self, cx: &mut Context<Self>) {
        self.schema_expanded = !self.schema_expanded;
        cx.notify();
    }

    /// Returns the currently loaded message key, if any.
    pub fn current_key(&self) -> Option<&str> {
        self.snapshot.as_ref().map(|s| s.key.as_str())
    }

    /// Returns the current map of variable names to experiment values.
    pub fn variable_values(&self) -> &BTreeMap<String, String> {
        &self.values
    }

    /// Updates a single variable value programmatically (used by tests).
    pub fn set_variable_value(
        &mut self,
        name: &str,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.values.insert(name.to_string(), value.clone());
        if let Some(field) = self.var_fields.iter().find(|f| f.spec.name == name) {
            field.input.update(cx, |input, cx| {
                input.set_value(value, window, cx);
            });
        }
        cx.notify();
    }

    /// Resets all variable inputs back to their inferred sensible defaults.
    pub fn reset_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        self.values = snapshot.default_values();
        for field in &self.var_fields {
            let default_val = field.spec.default_value.clone();
            field.input.update(cx, |input, cx| {
                input.set_value(default_val, window, cx);
            });
        }
        cx.notify();
    }

    /// Evaluates the current message across visible locales using the active variable values.
    pub fn rendered_previews(&self) -> Vec<(String, PreviewLocaleStatus, Option<String>)> {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return Vec::new();
        };
        self.visible_locale_indices
            .iter()
            .filter_map(|&real_ix| snapshot.locales.get(real_ix))
            .map(|entry| {
                let text = if entry.status == PreviewLocaleStatus::Missing {
                    None
                } else {
                    render_message_key(&entry.resource, &snapshot.key, &self.values)
                };
                (entry.locale.clone(), entry.status, text)
            })
            .collect()
    }

    /// Requests closing the split editor panel (parent intercepts if unsaved edits exist).
    pub fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(MessageEditorPanelEvent::Closed);
        cx.notify();
    }

    fn on_var_input_change(
        &mut self,
        var_name: &str,
        state: &Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let next = state.read(cx).value().to_string();
        if self.values.get(var_name).map(String::as_str) != Some(next.as_str()) {
            self.values.insert(var_name.to_string(), next);
            cx.notify();
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if self.editing_locale.is_some()
            && matches!(key, "enter" | "s")
            && (mods.platform || mods.control)
            && !mods.alt
            && !mods.shift
            && !mods.function
        {
            self.save_editing(window, cx);
            cx.stop_propagation();
            return;
        }
        if mods.control || mods.alt || mods.platform || mods.function {
            return;
        }
        if key == "escape" {
            if self.editing_locale.is_some() {
                self.cancel_inline_edit(window, cx);
            } else {
                self.close(cx);
            }
            cx.stop_propagation();
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let key_text = self
            .snapshot
            .as_ref()
            .map(|s| s.key.clone())
            .unwrap_or_default();

        PanelTitleBar::new("message-editor-title-bar")
            .test_support()
            .left(
                Icon::new(IconName::Pencil)
                    .size_3p5()
                    .text_color(cx.theme().primary),
            )
            .left(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .flex_shrink_0()
                    .child(t(keys::PREVIEW_MODAL_TITLE)),
            )
            .left(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(SharedString::from(key_text)),
            )
            .left_when(self.has_unsaved_changes(), || {
                status_chip(t(keys::PREVIEW_UNSAVED_BADGE), cx.theme().warning, cx)
                    .into_any_element()
            })
            .right_when(
                self.can_undo_ai_translation() && !self.is_translating_current(),
                || {
                    with_tooltip(
                        "message-editor-undo-tip",
                        t(keys::TOOLTIP_MESSAGE_EDITOR_UNDO_TRANSLATION),
                        Button::new("message-editor-undo-btn")
                            .accessibility_id("message-editor-panel.undo-translation")
                            .accessibility_label(t(keys::MESSAGE_EDITOR_UNDO_TRANSLATION_BTN))
                            .outline()
                            .xsmall()
                            .icon(IconName::Undo2)
                            .label(t(keys::MESSAGE_EDITOR_UNDO_TRANSLATION_BTN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request_undo_translation(cx);
                            })),
                    )
                    .into_any_element()
                },
            )
            .right_when(self.has_prev_message, || {
                with_tooltip(
                    "message-preview-prev-tip",
                    t(keys::TOOLTIP_PREVIEW_PREV_MESSAGE),
                    Button::new("message-preview-prev-btn")
                        .accessibility_id("message-editor-panel.prev-message")
                        .accessibility_label(t(keys::PREVIEW_PREV_MESSAGE_BTN))
                        .outline()
                        .xsmall()
                        .icon(IconName::ChevronLeft)
                        .label(t(keys::PREVIEW_PREV_MESSAGE_BTN))
                        .disabled(self.has_edit_error())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.request_prev_message(window, cx);
                        })),
                )
                .into_any_element()
            })
            .right(with_tooltip(
                "message-preview-next-tip",
                t(keys::TOOLTIP_PREVIEW_NEXT_MESSAGE),
                Button::new("message-preview-next-btn")
                    .accessibility_id("message-editor-panel.next-message")
                    .accessibility_label(t(keys::PREVIEW_NEXT_MESSAGE_BTN))
                    .outline()
                    .xsmall()
                    .label(t(keys::PREVIEW_NEXT_MESSAGE_BTN))
                    .icon(IconName::ChevronRight)
                    .disabled(!self.has_next_message || self.has_edit_error())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.request_next_message(window, cx);
                    })),
            ))
            .right(with_tooltip(
                "message-preview-close-tip",
                t(keys::TOOLTIP_MODAL_CLOSE),
                Button::new("message-preview-close-btn")
                    .accessibility_id("message-editor-panel.close")
                    .accessibility_label(t(keys::TOOLTIP_MODAL_CLOSE))
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close(cx);
                    })),
            ))
            .build(cx)
    }

    fn render_schema_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let var_count = self.var_fields.len();
        let chevron = if self.schema_expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let toggle_tip = t(keys::TOOLTIP_PREVIEW_SCHEMA_TOGGLE);
        let toggle_label = t(keys::PREVIEW_MODAL_SCHEMA_TOGGLE);
        let show_reset = self.schema_expanded && var_count > 0;

        v_flex()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.2))
            .child(
                h_flex()
                    .id("message-preview-schema-toggle")
                    .test_support()
                    .accessibility_id("message-editor-panel.schema.toggle")
                    .aria_label(toggle_tip.clone())
                    .tooltip(text_tooltip(toggle_tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .w_full()
                    .px_3()
                    .py_2()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().secondary.opacity(0.45)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_schema(cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(chevron)
                                    .size_3p5()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(toggle_label),
                            )
                            .child(
                                Tag::secondary()
                                    .xsmall()
                                    .child(SharedString::from(var_count.to_string())),
                            ),
                    )
                    .when(show_reset, |row| {
                        row.child(with_tooltip(
                            "message-preview-reset-tip",
                            t(keys::TOOLTIP_PREVIEW_SCHEMA_RESET),
                            Button::new("message-preview-reset-btn")
                                .accessibility_id("message-editor-panel.schema.reset")
                                .accessibility_label(t(keys::TOOLTIP_PREVIEW_SCHEMA_RESET))
                                .ghost()
                                .xsmall()
                                .label(t(keys::PREVIEW_MODAL_SCHEMA_RESET))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.reset_defaults(window, cx);
                                })),
                        ))
                    }),
            )
            .when(self.schema_expanded, |section| {
                section.child(self.render_schema_body(cx))
            })
    }

    fn render_schema_body(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.var_fields.is_empty() {
            return div()
                .id("message-preview-schema-empty")
                .test_support()
                .accessibility_id("message-editor-panel.schema.empty")
                .px_4()
                .pb_3()
                .pt_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::PREVIEW_MODAL_SCHEMA_EMPTY))
                .into_any_element();
        }

        let mut rows = Vec::with_capacity(self.var_fields.len());
        for (ix, field) in self.var_fields.iter().enumerate() {
            rows.push(self.render_variable_row(ix, field, cx));
        }

        v_flex()
            .id("message-preview-schema-body")
            .test_support()
            .accessibility_id("message-editor-panel.schema.body")
            .max_h(px(SCHEMA_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .px_3()
            .pb_3()
            .pt_1()
            .gap_2()
            .children(rows)
            .into_any_element()
    }

    fn render_variable_row(
        &self,
        ix: usize,
        field: &VariableField,
        cx: &Context<Self>,
    ) -> AnyElement {
        let var_name = field.spec.name.clone();
        let is_number = field.spec.kind == VariableKind::Number;
        let hints_label = if field.spec.variant_hints.is_empty() {
            None
        } else {
            let joined = field.spec.variant_hints.join(", ");
            Some(tf(
                keys::PREVIEW_MODAL_SCHEMA_HINTS,
                &[("hints", joined.as_str().into())],
            ))
        };
        let aria = tf(
            keys::PREVIEW_MODAL_VAR_ARIA,
            &[("name", var_name.as_str().into())],
        );
        let tip = tf(
            keys::TOOLTIP_PREVIEW_VAR_INPUT,
            &[("name", var_name.as_str().into())],
        );

        h_flex()
            .w_full()
            .items_start()
            .gap_3()
            .child(
                v_flex()
                    .w(px(160.))
                    .flex_shrink_0()
                    .pt_1()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(SharedString::from(format!("${var_name}"))),
                            )
                            .when(is_number, |row| {
                                row.child(
                                    Tag::secondary()
                                        .xsmall()
                                        .child(t(keys::PREVIEW_MODAL_SCHEMA_KIND_NUMBER)),
                                )
                            }),
                    )
                    .when_some(hints_label, |col, hint| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(SharedString::from(hint)),
                        )
                    }),
            )
            .child(
                div()
                    .id(("message-preview-var-wrap", ix))
                    .flex_1()
                    .min_w_0()
                    .tooltip(text_tooltip(tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .child(
                        Input::new(&field.input)
                            .accessibility_id(format!("message-editor-panel.var.{var_name}"))
                            .aria_label(aria)
                            .small(),
                    ),
            )
            .into_any_element()
    }

    fn render_translations_list(&self, cx: &Context<Self>) -> AnyElement {
        if self.snapshot.is_none() {
            return div().into_any_element();
        }

        if self.visible_locale_indices.is_empty() {
            return div()
                .px_4()
                .py_8()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t(keys::PREVIEW_MODAL_LOCALES_EMPTY))
                .into_any_element();
        }

        let view = cx.entity().clone();
        div()
            .id("message-preview-locale-list")
            .test_support()
            .accessibility_id("message-editor-panel.locale-list")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                list(self.list_state.clone(), move |ix, _window, cx| {
                    view.update(cx, |this, cx| this.render_virtual_locale_row(ix, cx))
                })
                .size_full(),
            )
            .vertical_scrollbar(&self.list_state)
            .into_any_element()
    }

    fn render_virtual_locale_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return div().into_any_element();
        };
        let Some(&real_ix) = self.visible_locale_indices.get(ix) else {
            return div().into_any_element();
        };
        let Some(entry) = snapshot.locales.get(real_ix) else {
            return div().into_any_element();
        };
        let is_first = ix == 0;
        let is_last = ix + 1 == self.visible_locale_indices.len();
        div()
            .w_full()
            .px_3()
            .when(is_first, |el| el.pt_3())
            .pb(if is_last { px(12.) } else { px(8.) })
            .child(self.render_locale_preview_row(ix, &snapshot.key, entry, cx))
            .into_any_element()
    }

    fn render_locale_preview_row(
        &self,
        ix: usize,
        key: &str,
        entry: &PreviewLocaleEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (status_label, status_color) = status_badge_style(entry.status, cx);
        let is_editing = self.editing_locale.as_deref() == Some(entry.locale.as_str());
        let rendered = if entry.status == PreviewLocaleStatus::Missing {
            None
        } else {
            render_message_key(&entry.resource, key, &self.values)
        };

        let (display_text, is_muted) = match rendered {
            None => (t(keys::PREVIEW_MODAL_MISSING_TEXT), true),
            Some(text) if text.trim().is_empty() => (t(keys::PREVIEW_MODAL_EMPTY_TEXT), true),
            Some(text) => (text, false),
        };

        let is_dirty = self.dirty_locales.contains_key(&entry.locale);

        if is_editing && let Some(ref edit_input) = self.edit_input {
            let is_note_edit = self.editing_mode == MessageEditMode::Note;
            let save_tip = t(keys::TOOLTIP_PREVIEW_EDIT_SAVE);
            let edit_diag = if is_note_edit {
                None
            } else {
                self.edit_diagnostic.clone()
            };
            let has_error = !is_note_edit && self.has_edit_error();
            let border_color = if has_error {
                cx.theme().danger
            } else if is_note_edit {
                cx.theme().info
            } else {
                cx.theme().primary
            };
            let bg_color = if is_note_edit {
                cx.theme().info.opacity(0.06)
            } else {
                cx.theme().primary.opacity(0.05)
            };
            return v_flex()
                .id(("message-preview-locale-row", ix))
                .test_support()
                .accessibility_id(format!("message-editor-panel.locale.{}", entry.locale))
                .w_full()
                .px_3()
                .py_2p5()
                .gap_2()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(border_color)
                .bg(bg_color)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().foreground)
                                        .child(SharedString::from(entry.locale.clone())),
                                )
                                .when(is_note_edit, |this| {
                                    this.child(status_chip(
                                        t(keys::MESSAGE_EDITOR_EDITING_NOTE_BADGE),
                                        cx.theme().info,
                                        cx,
                                    ))
                                })
                                .when(!is_note_edit, |this| {
                                    this.child(status_chip(status_label, status_color, cx))
                                })
                                .when(!is_note_edit && is_dirty, |this| {
                                    this.child(status_chip(
                                        t(keys::PREVIEW_UNSAVED_BADGE),
                                        cx.theme().warning,
                                        cx,
                                    ))
                                }),
                        )
                        .child(with_tooltip(
                            ("preview-edit-save-tip", ix),
                            save_tip.clone(),
                            Button::new(("preview-edit-save", ix))
                                .accessibility_id("message-editor-panel.edit-save")
                                .accessibility_label(save_tip)
                                .xsmall()
                                .primary()
                                .disabled(has_error)
                                .label(t(keys::PREVIEW_EDIT_SAVE_BTN))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.save_editing(window, cx);
                                })),
                        )),
                )
                .child(
                    Textarea::new(edit_input)
                        .accessibility_id(format!("message-editor-panel.edit.{}", entry.locale))
                        .aria_label(tf(
                            keys::PREVIEW_EDIT_PLACEHOLDER,
                            &[("locale", entry.locale.as_str().into())],
                        ))
                        .h(px(84.))
                        .w_full(),
                )
                .when_some(edit_diag, |this, diag| {
                    let color = if diag.severity == Severity::Error {
                        cx.theme().danger
                    } else {
                        cx.theme().warning
                    };
                    let text = if diag.code.is_empty() {
                        diag.message
                    } else {
                        format!("[{}] {}", diag.code, diag.message)
                    };
                    this.child(
                        div()
                            .text_xs()
                            .text_color(color)
                            .child(SharedString::from(text)),
                    )
                })
                .into_any_element();
        }

        let aria = format!("{}: {}", entry.locale, display_text);
        let target_disabled = !entry.is_source && self.is_translating_current();
        let edit_tip = tf(
            keys::TOOLTIP_PREVIEW_CLICK_TO_EDIT,
            &[("locale", entry.locale.as_str().into())],
        );
        let loc_for_click = entry.locale.clone();
        let is_identical_approved = !entry.is_source && entry.is_identical;
        let is_stale_entry = !entry.is_source && entry.status == PreviewLocaleStatus::Stale;
        let can_accept_identical = !entry.is_source
            && entry.status == PreviewLocaleStatus::Untranslated
            && entry
                .raw_value
                .as_deref()
                .is_some_and(|v| !v.trim().is_empty());

        let row = v_flex()
            .id(("message-preview-locale-row", ix))
            .test_support()
            .accessibility_id(format!("message-editor-panel.locale.{}", entry.locale))
            .aria_label(aria)
            .when(!target_disabled, |row| {
                row.tooltip(text_tooltip(edit_tip))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .cursor_pointer()
                    .hover(|s| s.border_color(cx.theme().primary.opacity(0.75)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_editing_locale(&loc_for_click, window, cx);
                    }))
            })
            .when(target_disabled, |row| row.opacity(0.5).cursor_default())
            .w_full()
            .px_3()
            .py_2p5()
            .gap_1()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(if entry.is_source {
                cx.theme().primary.opacity(0.45)
            } else {
                cx.theme().border
            })
            .bg(if entry.is_source {
                cx.theme().primary.opacity(0.06)
            } else {
                cx.theme().background
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(SharedString::from(entry.locale.clone())),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .when(is_dirty, |this| {
                                this.child(status_chip(
                                    t(keys::PREVIEW_UNSAVED_BADGE),
                                    cx.theme().warning,
                                    cx,
                                ))
                            })
                            .when(is_identical_approved, |this| {
                                this.child(
                                    div()
                                        .id(("message-preview-identical-badge", ix))
                                        .tooltip(text_tooltip(t(
                                            keys::TOOLTIP_PREVIEW_BADGE_IDENTICAL,
                                        )))
                                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                                        .child(status_chip(
                                            t(keys::PREVIEW_BADGE_IDENTICAL),
                                            cx.theme().muted_foreground,
                                            cx,
                                        )),
                                )
                            })
                            .child(status_chip(status_label, status_color, cx))
                            .when(!target_disabled, |this| {
                                this.child(
                                    Icon::new(IconName::Pencil)
                                        .size_3()
                                        .text_color(cx.theme().muted_foreground),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .text_sm()
                    .text_color(if is_muted {
                        cx.theme().muted_foreground
                    } else {
                        cx.theme().foreground
                    })
                    .child(SharedString::from(display_text)),
            );
        let note_body = self
            .locale_notes
            .get(&entry.locale)
            .filter(|n| !n.trim().is_empty())
            .cloned();
        let has_note = note_body.is_some();
        let row = row.when_some(note_body, |this, note_body| {
            this.child(self.render_locale_note_disclosure(ix, &entry.locale, note_body, cx))
        });

        let panel_entity = cx.entity().clone();
        let row_locale = entry.locale.clone();
        let row_key = key.to_string();
        let row_proj_ix = self.project_ix;
        if !entry.is_source {
            let can_translate_row =
                self.ai_available && !self.is_translating_current() && !self.has_edit_error();
            row.context_menu(move |menu, _window, _cx| {
                build_target_locale_row_context_menu(
                    menu,
                    panel_entity.clone(),
                    row_proj_ix,
                    row_key.clone(),
                    row_locale.clone(),
                    can_accept_identical,
                    is_identical_approved,
                    is_stale_entry,
                    can_translate_row,
                    has_note,
                )
            })
            .into_any_element()
        } else {
            let target_locales: Vec<String> = self
                .snapshot
                .as_ref()
                .map(|s| {
                    s.locales
                        .iter()
                        .filter(|e| !e.is_source)
                        .map(|e| e.locale.clone())
                        .collect()
                })
                .unwrap_or_default();
            let can_translate_all = self.ai_available
                && !self.is_translating_current()
                && !target_locales.is_empty()
                && !self.has_edit_error();
            row.context_menu(move |menu, window, cx| {
                build_source_locale_row_context_menu(
                    menu,
                    panel_entity.clone(),
                    row_proj_ix,
                    row_key.clone(),
                    row_locale.clone(),
                    target_locales.clone(),
                    can_translate_all,
                    has_note,
                    window,
                    cx,
                )
            })
            .into_any_element()
        }
    }
    fn render_locale_note_disclosure(
        &self,
        ix: usize,
        locale: &str,
        note_body: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self.expanded_note_locales.contains(locale);
        let chevron = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let loc_toggle = locale.to_string();
        let loc_edit_card = locale.to_string();
        let loc_edit = locale.to_string();
        let preview_line = note_body
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_string();

        v_flex()
            .id(("message-editor-note-wrap", ix))
            .w_full()
            .pt_1()
            .mt_0p5()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.6))
            .gap_1()
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                h_flex()
                    .id(("message-editor-note-toggle", ix))
                    .test_support()
                    .accessibility_id(format!("message-editor-panel.note-toggle.{locale}"))
                    .aria_label(t(keys::TOOLTIP_MESSAGE_EDITOR_NOTE_TOGGLE))
                    .tooltip(text_tooltip(t(keys::TOOLTIP_MESSAGE_EDITOR_NOTE_TOGGLE)))
                    .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(cx.theme().info)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_note_expanded(&loc_toggle, cx);
                    }))
                    .child(Icon::new(chevron).size_3().text_color(cx.theme().info))
                    .child(
                        div()
                            .font_medium()
                            .flex_shrink_0()
                            .child(t(keys::MESSAGE_EDITOR_NOTE_TOGGLE)),
                    )
                    .when(!expanded && !preview_line.is_empty(), |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(SharedString::from(preview_line)),
                        )
                    }),
            )
            .when(expanded, |col| {
                col.child(
                    h_flex()
                        .id(("message-editor-note-body", ix))
                        .test_support()
                        .accessibility_id(format!("message-editor-panel.note-body.{locale}"))
                        .aria_label(t(keys::CTX_EDIT_NOTES))
                        .tooltip(text_tooltip(t(keys::CTX_EDIT_NOTES)))
                        .tooltip_show_delay(crate::TOOLTIP_SHOW_DELAY)
                        .w_full()
                        .items_start()
                        .justify_between()
                        .gap_2()
                        .px_2()
                        .py_1p5()
                        .rounded(cx.theme().radius)
                        .bg(cx.theme().info.opacity(0.08))
                        .cursor_pointer()
                        .hover(|s| s.bg(cx.theme().info.opacity(0.14)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.start_editing_note(&loc_edit_card, window, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child(SharedString::from(note_body)),
                        )
                        .child(with_tooltip(
                            ("message-editor-note-edit-tip", ix),
                            t(keys::CTX_EDIT_NOTES),
                            Button::new(("message-editor-note-edit-btn", ix))
                                .accessibility_id(format!(
                                    "message-editor-panel.note-edit.{locale}"
                                ))
                                .accessibility_label(t(keys::CTX_EDIT_NOTES))
                                .xsmall()
                                .ghost()
                                .icon(IconName::Pencil)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.start_editing_note(&loc_edit, window, cx);
                                })),
                        )),
                )
            })
            .into_any_element()
    }
}

fn append_locale_row_common_context_menu(
    menu: PopupMenu,
    panel_entity: Entity<MessageEditorPanel>,
    project_ix: Option<usize>,
    key: String,
    locale: String,
    has_note: bool,
) -> PopupMenu {
    let panel_goto = panel_entity.clone();
    let key_goto = key.clone();
    let loc_goto = locale.clone();
    let panel_note = panel_entity.clone();
    let loc_note = locale.clone();
    let panel_hist = panel_entity.clone();
    let loc_hist = locale.clone();
    let note_label = if has_note {
        t(keys::CTX_EDIT_NOTES)
    } else {
        t(keys::CTX_ADD_NOTES)
    };
    let note_icon = if has_note {
        IconName::Pencil
    } else {
        IconName::MessageSquareText
    };
    let menu = menu
        .item(
            PopupMenuItem::new(t(keys::SUMMARY_CTX_GO_TO_MESSAGE))
                .icon(IconName::FileText)
                .on_click(move |_, _window, cx| {
                    panel_goto.update(cx, |_, cx| {
                        cx.emit(MessageEditorPanelEvent::GoToMessageInFile {
                            project_ix,
                            key: key_goto.clone(),
                            locale: loc_goto.clone(),
                        });
                    });
                }),
        )
        .item(
            PopupMenuItem::new(note_label)
                .icon(note_icon)
                .on_click(move |_, window, cx| {
                    panel_note.update(cx, |panel, cx| {
                        panel.start_editing_note(&loc_note, window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new(t(keys::CTX_SHOW_MESSAGE_HISTORY))
                .icon(IconName::Undo2)
                .on_click(move |_, _window, cx| {
                    panel_hist.update(cx, |_, cx| {
                        cx.emit(MessageEditorPanelEvent::ShowMessageHistory {
                            project_ix,
                            key: key.clone(),
                            locale: Some(loc_hist.clone()),
                        });
                    });
                }),
        );
    if has_note {
        menu.separator().item(
            PopupMenuItem::new(t(keys::CTX_DELETE_NOTES))
                .icon(IconName::Trash)
                .danger()
                .on_click(move |_, _window, cx| {
                    panel_entity.update(cx, |panel, cx| {
                        panel.delete_locale_note(&locale, cx);
                    });
                }),
        )
    } else {
        menu
    }
}

#[allow(clippy::too_many_arguments)]
fn build_source_locale_row_context_menu(
    menu: PopupMenu,
    panel_entity: Entity<MessageEditorPanel>,
    project_ix: Option<usize>,
    key: String,
    locale: String,
    target_locales: Vec<String>,
    can_translate_all: bool,
    has_note: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = append_translate_all_and_language_menu(
        menu,
        panel_entity.clone(),
        target_locales,
        can_translate_all,
        window,
        cx,
    );
    append_locale_row_common_context_menu(
        menu.separator(),
        panel_entity,
        project_ix,
        key,
        locale,
        has_note,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_target_locale_row_context_menu(
    mut menu: PopupMenu,
    panel_entity: Entity<MessageEditorPanel>,
    project_ix: Option<usize>,
    key: String,
    locale: String,
    can_accept_identical: bool,
    is_identical_approved: bool,
    is_stale_entry: bool,
    can_translate_row: bool,
    has_note: bool,
) -> PopupMenu {
    if is_stale_entry {
        let panel_up = panel_entity.clone();
        let loc_up = locale.clone();
        let key_up = key.clone();
        menu = menu.item(
            PopupMenuItem::new(t(keys::SUMMARY_CTX_MARK_UP_TO_DATE))
                .icon(IconName::Check)
                .on_click(move |_, _window, cx| {
                    panel_up.update(cx, |_, cx| {
                        cx.emit(MessageEditorPanelEvent::MarkUpToDate {
                            project_ix,
                            key: key_up.clone(),
                            locale: loc_up.clone(),
                        });
                    });
                }),
        );
    } else if can_accept_identical || is_identical_approved {
        let approved = can_accept_identical;
        let label = if approved {
            t(keys::SUMMARY_CTX_ACCEPT_AS_TRANSLATED)
        } else {
            t(keys::SUMMARY_CTX_MARK_AS_UNTRANSLATED)
        };
        let icon = if approved {
            IconName::Check
        } else {
            IconName::Undo2
        };
        let panel_toggle = panel_entity.clone();
        let loc_toggle = locale.clone();
        let key_toggle = key.clone();
        menu = menu.item(
            PopupMenuItem::new(label)
                .icon(icon)
                .on_click(move |_, _window, cx| {
                    panel_toggle.update(cx, |_, cx| {
                        cx.emit(MessageEditorPanelEvent::SetApprovedIdentical {
                            project_ix,
                            key: key_toggle.clone(),
                            locale: loc_toggle.clone(),
                            approved,
                        });
                    });
                }),
        );
    }
    let panel_translate = panel_entity.clone();
    let loc_translate = locale.clone();
    let menu = menu
        .item(
            PopupMenuItem::new(t(keys::MESSAGE_EDITOR_CTX_TRANSLATE))
                .icon(IconName::Sparkles)
                .disabled(!can_translate_row)
                .on_click(move |_, window, cx| {
                    panel_translate.update(cx, |panel, cx| {
                        panel.request_translate_targets(vec![loc_translate.clone()], window, cx);
                    });
                }),
        )
        .separator();
    append_locale_row_common_context_menu(menu, panel_entity, project_ix, key, locale, has_note)
}

fn reclassify_target_statuses(snapshot: &mut MessagePreviewSnapshot) {
    let key = snapshot.key.clone();
    let is_protected = snapshot.is_protected;
    let source_hash = snapshot
        .locales
        .iter()
        .find(|e| e.is_source)
        .and_then(|e| find_pattern_by_key(&e.resource, &key))
        .map(hash_pattern);
    for entry in &mut snapshot.locales {
        if entry.is_source || entry.status == PreviewLocaleStatus::Missing {
            continue;
        }
        let raw = entry.raw_value.as_deref().unwrap_or("");
        entry.status = classify_edited_preview_status(
            &entry.resource,
            &key,
            raw,
            source_hash,
            is_protected,
            entry.is_identical,
            entry.status == PreviewLocaleStatus::Stale,
        );
    }
}

fn classify_edited_preview_status(
    resource: &polyglot_lib::LocaleResource,
    key: &str,
    raw_value: &str,
    source_hash: Option<u64>,
    is_protected: bool,
    is_approved_identical: bool,
    was_stale: bool,
) -> PreviewLocaleStatus {
    let Some(pat) = find_pattern_by_key(resource, key) else {
        return PreviewLocaleStatus::Missing;
    };
    let h = hash_pattern(pat);
    if raw_value.trim().is_empty() {
        return PreviewLocaleStatus::Untranslated;
    }
    if source_hash == Some(h) {
        return if is_protected {
            PreviewLocaleStatus::Protected
        } else if is_approved_identical {
            PreviewLocaleStatus::Translated
        } else {
            PreviewLocaleStatus::Untranslated
        };
    }
    if was_stale {
        PreviewLocaleStatus::Stale
    } else {
        PreviewLocaleStatus::Translated
    }
}

impl MessageEditorPanel {
    fn render_translation_status_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let phase = self.current_translation_phase()?.clone();
        let banner = match phase {
            MessageTranslationPhase::Translating {
                provider_label,
                model_name,
            } => h_flex()
                .id("message-editor-translating-banner")
                .test_support()
                .accessibility_id("message-editor-panel.translating-status")
                .w_full()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().primary.opacity(0.08))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .flex_1()
                        .child(Spinner::new().xsmall().color(cx.theme().primary))
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .flex_shrink_0()
                                .child(t(keys::MESSAGE_EDITOR_TRANSLATING_STATUS)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(SharedString::from(format!(
                                    "{provider_label} · {model_name}"
                                ))),
                        ),
                )
                .child(with_tooltip(
                    "message-editor-cancel-translation-tip",
                    t(keys::TOOLTIP_MESSAGE_EDITOR_CANCEL_TRANSLATION),
                    Button::new("message-editor-cancel-translation-btn")
                        .accessibility_id("message-editor-panel.cancel-translation")
                        .accessibility_label(t(keys::MESSAGE_EDITOR_CANCEL_TRANSLATION_BTN))
                        .ghost()
                        .xsmall()
                        .label(t(keys::MESSAGE_EDITOR_CANCEL_TRANSLATION_BTN))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.request_cancel_translation(cx);
                        })),
                ))
                .into_any_element(),
            MessageTranslationPhase::Saving => h_flex()
                .id("message-editor-saving-banner")
                .test_support()
                .accessibility_id("message-editor-panel.saving-status")
                .w_full()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().primary.opacity(0.08))
                .items_center()
                .gap_2()
                .child(Spinner::new().xsmall().color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .child(t(keys::MESSAGE_EDITOR_SAVING_STATUS)),
                )
                .into_any_element(),
        };
        Some(banner)
    }

    fn render_translation_notice_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.translation_notice.as_ref()?;
        Some(
            h_flex()
                .id("message-editor-translate-notice-banner")
                .test_support()
                .accessibility_id("message-editor-panel.translate-notice")
                .w_full()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().info.opacity(0.35))
                .bg(cx.theme().info.opacity(0.08))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::Info)
                                .size_3p5()
                                .flex_shrink_0()
                                .text_color(cx.theme().info),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child(SharedString::from(notice.clone())),
                        ),
                )
                .child(
                    Button::new("message-editor-dismiss-notice-btn")
                        .accessibility_id("message-editor-panel.dismiss-translate-notice")
                        .accessibility_label(t(keys::TOOLTIP_MODAL_CLOSE))
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_translation_notice(None, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    fn render_translation_error_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let err = self.translation_error.as_ref()?;
        let msg = tf(
            keys::MESSAGE_EDITOR_TRANSLATE_ERROR,
            &[("error", err.as_str().into())],
        );
        Some(
            h_flex()
                .id("message-editor-translate-error-banner")
                .test_support()
                .accessibility_id("message-editor-panel.translate-error")
                .w_full()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().danger.opacity(0.35))
                .bg(cx.theme().danger.opacity(0.08))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(msg),
                )
                .child(
                    Button::new("message-editor-dismiss-error-btn")
                        .accessibility_id("message-editor-panel.dismiss-translate-error")
                        .accessibility_label(t(keys::TOOLTIP_MODAL_CLOSE))
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_translation_error(None, cx);
                        })),
                )
                .into_any_element(),
        )
    }
}

fn status_badge_style(status: PreviewLocaleStatus, cx: &App) -> (String, Hsla) {
    crate::status_badge_style(MessageStatusBadge::from(status), cx)
}

fn append_translate_all_and_language_menu(
    menu: PopupMenu,
    panel_entity: Entity<MessageEditorPanel>,
    target_locales: Vec<String>,
    can_translate: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let panel_all = panel_entity.clone();
    let all_targets = target_locales.clone();
    let menu = menu.item(
        PopupMenuItem::new(t(keys::MESSAGE_EDITOR_CTX_TRANSLATE))
            .icon(IconName::Sparkles)
            .disabled(!can_translate)
            .on_click(move |_, window, cx| {
                let targets = all_targets.clone();
                panel_all.update(cx, |panel, cx| {
                    panel.request_translate_targets(targets, window, cx);
                });
            }),
    );
    if !can_translate {
        menu.item(
            PopupMenuItem::new(t(keys::MESSAGE_EDITOR_CTX_TRANSLATE_LANGUAGE))
                .icon(IconName::Languages)
                .disabled(true),
        )
    } else {
        menu.submenu_with_icon(
            Some(Icon::new(IconName::Languages)),
            t(keys::MESSAGE_EDITOR_CTX_TRANSLATE_LANGUAGE),
            window,
            cx,
            move |sub, _window, _cx| {
                build_translate_language_submenu(sub, panel_entity.clone(), &target_locales)
            },
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn build_message_editor_context_menu(
    menu: PopupMenu,
    panel_entity: Entity<MessageEditorPanel>,
    project_ix: Option<usize>,
    message_key: Option<String>,
    target_locales: Vec<String>,
    can_translate: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = append_translate_all_and_language_menu(
        menu,
        panel_entity.clone(),
        target_locales,
        can_translate,
        window,
        cx,
    );
    let has_key = message_key.is_some();
    menu.separator().item(
        PopupMenuItem::new(t(keys::CTX_SHOW_MESSAGE_HISTORY))
            .icon(IconName::Undo2)
            .disabled(!has_key)
            .on_click(move |_, _window, cx| {
                if let Some(key) = message_key.clone() {
                    panel_entity.update(cx, |_, cx| {
                        cx.emit(MessageEditorPanelEvent::ShowMessageHistory {
                            project_ix,
                            key,
                            locale: None,
                        });
                    });
                }
            }),
    )
}

fn build_translate_language_submenu(
    mut sub: PopupMenu,
    panel_entity: Entity<MessageEditorPanel>,
    target_locales: &[String],
) -> PopupMenu {
    for loc in target_locales {
        let loc_owned = loc.clone();
        let label = format_locale_menu_label(loc);
        let panel_loc = panel_entity.clone();
        sub = sub.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let single = vec![loc_owned.clone()];
            panel_loc.update(cx, |panel, cx| {
                panel.request_translate_targets(single, window, cx);
            });
        }));
    }
    sub
}

fn format_locale_menu_label(tag: &str) -> String {
    if let Some(info) = polyglot_lib::find_supported_locale(tag) {
        format!("{} ({tag})", info.english_name)
    } else {
        tag.to_string()
    }
}

impl Render for MessageEditorPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_empty_filter = self.empty_filter_notice && !self.has_unsaved_changes();
        let has_variables = !self.var_fields.is_empty();
        let target_locales: Vec<String> = self
            .snapshot
            .as_ref()
            .map(|s| {
                s.locales
                    .iter()
                    .filter(|e| !e.is_source)
                    .map(|e| e.locale.clone())
                    .collect()
            })
            .unwrap_or_default();
        let can_translate = self.ai_available
            && !show_empty_filter
            && !self.is_translating_current()
            && !target_locales.is_empty()
            && !self.has_edit_error();
        let panel_entity = cx.entity().clone();
        let panel_proj_ix = self.project_ix;
        let panel_message_key = self.snapshot.as_ref().map(|s| s.key.clone());

        v_flex()
            .id("message-preview-panel")
            .test_support()
            .accessibility_id("message-editor-panel.panel")
            .size_full()
            .overflow_hidden()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_key_down))
            .context_menu(move |menu, window, cx| {
                build_message_editor_context_menu(
                    menu,
                    panel_entity.clone(),
                    panel_proj_ix,
                    panel_message_key.clone(),
                    target_locales.clone(),
                    can_translate,
                    window,
                    cx,
                )
            })
            .child(self.render_header(cx))
            .when_some(self.render_translation_status_banner(cx), |this, banner| {
                this.child(banner)
            })
            .when_some(self.render_translation_notice_banner(cx), |this, banner| {
                this.child(banner)
            })
            .when_some(self.render_translation_error_banner(cx), |this, banner| {
                this.child(banner)
            })
            .when(show_empty_filter, |this| {
                this.child(
                    v_flex()
                        .id("message-preview-empty-filter")
                        .test_support()
                        .accessibility_id("message-editor-panel.empty-filter")
                        .flex_1()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .px_6()
                        .gap_2()
                        .child(
                            Icon::new(IconName::Search)
                                .size_6()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(t(keys::PREVIEW_EMPTY_FILTER_TITLE)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .text_center()
                                .child(t(keys::PREVIEW_EMPTY_FILTER_BODY)),
                        ),
                )
            })
            .when(!show_empty_filter, |this| {
                this.when(has_variables, |this| {
                    this.child(self.render_schema_section(cx))
                })
                .child(self.render_translations_list(cx))
            })
    }
}
