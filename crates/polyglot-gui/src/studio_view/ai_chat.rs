use super::*;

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
pub(super) struct AbortOnDrop(pub(super) tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Selectable `provider::model` item inside the grouped model dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelOption {
    pub(super) provider_label: SharedString,
    pub(super) model: SharedString,
    /// Full `genai` namespaced model specification (`"provider::model"`), or empty if disabled.
    pub(super) spec: SharedString,
    pub(super) disabled: bool,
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
pub(super) struct ModelSelectDelegate {
    groups: Vec<SelectGroup<ModelOption>>,
    matched: Vec<(usize, Vec<usize>)>,
}

impl ModelSelectDelegate {
    pub(super) fn new(groups: Vec<SelectGroup<ModelOption>>) -> Self {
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
pub(super) enum ToolCallStatus {
    Preparing,
    Running,
    Done,
    Error,
}

#[derive(Debug, Clone)]
pub(super) enum ChatEntry {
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
pub(super) struct WindowAiSession {
    /// Unique identifier for the current chat conversation (rotated on Clear Chat).
    pub(super) session_id: String,
    /// Active transcript context for the currently running turn (used to log `Stopped` on cancel).
    pub(super) active_transcript_ctx: Option<crate::ai::transcript::TranscriptContext>,
    pub(super) entries: Vec<ChatEntry>,
    pub(super) history: Vec<genai::chat::ChatMessage>,
    pub(super) draft_input: String,
    pub(super) streaming: bool,
    pub(super) dirty_uncompiled: bool,
    /// Canonical `polyglot.toml` paths targeted by the active (or most recently finished) AI turn.
    pub(super) active_target_keys: Vec<PathBuf>,
    /// Process-wide RAII write lock preventing concurrent AI edits across windows.
    pub(super) lock_guard: Option<crate::ProjectLockGuard>,
    pub(super) task: Option<Task<()>>,
    /// Periodic UI tick task while streaming so elapsed turn/session durations stay live.
    pub(super) timer_task: Option<Task<()>>,
    pub(super) watch_mute_until: Option<Instant>,
    /// Cumulative token usage across all turns in the current window conversation.
    pub(super) session_usage: TokenUsage,
    /// Cumulative wall-clock duration across all completed turns in the current conversation.
    pub(super) session_duration: Duration,
    /// Token usage accumulated across all rounds of the currently running turn.
    pub(super) current_turn_usage: TokenUsage,
    /// Start timestamp of the currently running turn.
    pub(super) current_turn_started_at: Option<Instant>,
}

impl WindowAiSession {
    pub(super) fn new() -> Self {
        Self {
            session_id: polyglot_lib::new_uuid_v4(),
            active_transcript_ctx: None,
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

    pub(super) fn live_turn_elapsed(&self) -> Option<Duration> {
        self.streaming
            .then(|| self.current_turn_started_at.map(|s| s.elapsed()))
            .flatten()
    }

    pub(super) fn live_session_duration(&self) -> Duration {
        self.session_duration
            .saturating_add(self.live_turn_elapsed().unwrap_or(Duration::ZERO))
    }

    pub(super) fn is_empty_conversation(&self) -> bool {
        self.entries.len() <= 1 && matches!(self.entries.first(), Some(ChatEntry::Welcome))
    }

    pub(super) fn is_watch_muted(&self) -> bool {
        self.streaming
            || self
                .watch_mute_until
                .is_some_and(|until| Instant::now() < until)
    }

    pub(super) fn finish_open_assistant_stream(&mut self, stopped: bool) {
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

pub(super) enum TurnChannelMsg {
    Event(AgentEvent),
    History(Vec<genai::chat::ChatMessage>),
}

pub(super) fn record_tool_finished(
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

pub(super) fn format_usage_details(usage: TokenUsage) -> Option<String> {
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

pub(super) fn format_usage_tooltip(
    usage: TokenUsage,
    duration: Option<Duration>,
    is_session: bool,
) -> String {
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

pub(super) fn format_turn_usage_badge(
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

pub(super) fn mark_running_tools_aborted(session: &mut WindowAiSession) {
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

impl PolyglotStudio {
    pub(super) fn is_ai_assistant_available(&self) -> bool {
        self.ai_has_models && self.selected_model.is_some()
    }

    pub(super) fn submit_ai_quick_prompt(
        &mut self,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_ai_assistant_available() || !self.has_active_ai_scope() {
            return;
        }
        if self.is_any_ai_control_active() {
            return;
        }
        if !self.show_ai_chat {
            self.set_ai_chat_visible(true, cx);
        }
        self.start_ai_turn(prompt, window, cx);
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
        self.sync_message_editor_auto_translate_flag(cx);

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

    pub(super) fn has_active_ai_scope(&self) -> bool {
        self.model.active_workspace_summary_ix.is_some() || self.model.active_project_ix.is_some()
    }

    pub(super) fn active_ai_session(&self) -> &WindowAiSession {
        &self.ai_session
    }

    /// Returns whether message-editor background auto-translation is currently running.
    #[cfg(debug_assertions)]
    pub fn debug_is_message_editor_translating(&self) -> bool {
        self.is_message_editor_translating()
    }

    /// Returns whether the active project is currently locked by AI control (AI assistant or
    /// message-editor auto-translation).
    #[cfg(debug_assertions)]
    pub fn debug_is_active_project_ai_locked(&self) -> bool {
        self.is_active_project_ai_locked()
    }

    /// Returns whether filesystem watcher events are currently muted for `config_path`.
    #[cfg(debug_assertions)]
    pub fn debug_is_project_watch_muted(&self, config_path: &Path) -> bool {
        self.is_project_watch_muted(config_path)
    }

    /// Returns whether the AI assistant chat panel is currently streaming a turn.
    #[cfg(debug_assertions)]
    pub fn debug_is_ai_chat_streaming(&self) -> bool {
        self.ai_session.streaming
    }

    /// Attempts to submit an AI assistant prompt using the active model/scope (for tests).
    #[cfg(debug_assertions)]
    pub fn debug_submit_ai_prompt(
        &mut self,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_ai_quick_prompt(prompt, window, cx);
    }

    pub(super) fn is_message_editor_translating(&self) -> bool {
        self.message_editor_translate_target.is_some()
            || self.message_editor_translate_lock_key.is_some()
    }

    pub(super) fn is_any_ai_control_active(&self) -> bool {
        self.ai_session.streaming || self.is_message_editor_translating()
    }

    pub(super) fn is_project_ai_running(&self, config_path: &Path) -> bool {
        let key = canonical_config_key(config_path);
        (self.ai_session.streaming && self.ai_session.active_target_keys.contains(&key))
            || self.message_editor_translate_lock_key.as_ref() == Some(&key)
            || crate::is_project_locked_globally(&key)
    }

    pub(super) fn is_active_project_ai_locked(&self) -> bool {
        if !self.is_any_ai_control_active() {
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

    pub(super) fn is_project_watch_muted(&self, config_path: &Path) -> bool {
        let key = canonical_config_key(config_path);
        if self.ai_session.is_watch_muted() && self.ai_session.active_target_keys.contains(&key) {
            return true;
        }
        if self.message_editor_translate_lock_key.as_ref() == Some(&key) {
            return true;
        }
        self.message_editor_translate_watch_mute
            .as_ref()
            .is_some_and(|(muted_key, until)| muted_key == &key && Instant::now() < *until)
    }

    pub(super) fn save_active_chat_draft(&mut self, cx: &mut Context<Self>) {
        self.ai_session.draft_input = self.chat_input.read(cx).value().to_string();
    }

    pub(super) fn restore_active_chat_draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.ai_session.draft_input.clone();
        self.chat_input.update(cx, |input, cx| {
            input.set_value(draft, window, cx);
        });
    }

    /// Shows or hides the AI assistant chat panel and updates menu checkmarks and persisted layout.
    pub fn set_ai_chat_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_ai_chat = visible;
        self.sync_app_menus(cx);
        self.persist_session(cx);
        cx.notify();
    }

    pub(super) fn refresh_ai_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai_providers = detect_available_providers(&self.ai_keystore, process_env);
        self.ai_models_loading = true;
        let providers = self.ai_providers.clone();
        let local_providers = self.settings.enabled_local_providers();
        let client = self.ai_client.clone();
        let rt = self.tokio_rt.clone();
        cx.notify();

        self.model_load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let catalog: Vec<ProviderModels> = cx
                .background_spawn(async move {
                    rt.block_on(load_model_catalog_with_local(
                        &client,
                        &providers,
                        &local_providers,
                    ))
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.apply_model_catalog(catalog, window, cx);
            });
        }));
    }

    pub(super) fn apply_model_catalog(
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
        self.sync_message_editor_auto_translate_flag(cx);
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

    pub(super) fn on_model_select_event(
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

    pub(super) fn on_chat_input_event(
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

    pub(super) fn submit_chat_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_active_ai_scope() || self.is_any_ai_control_active() || !self.ai_has_models {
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

    pub(super) fn build_project_context_for(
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

    pub(super) fn build_workspace_ai_scope(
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

    pub(super) fn build_active_ai_scope(
        &self,
    ) -> (Option<AiPromptContext>, Option<ToolTarget>, Vec<PathBuf>) {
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

    pub(super) fn trigger_auto_translate_for_project(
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

    pub(super) fn trigger_auto_translate_for_workspace(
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

    pub(super) fn start_update_translations_ai_turn(
        &mut self,
        project_ix: usize,
        workspace_ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.show_ai_chat {
            self.set_ai_chat_visible(true, cx);
        }
        if let Some(ws_ix) = workspace_ix {
            if self.model.active_workspace_summary_ix != Some(ws_ix) {
                self.open_workspace_overview(ws_ix, window, cx);
            }
        } else if self.model.active_workspace_summary_ix.is_some()
            || self.model.active_project_ix != Some(project_ix)
        {
            self.focus_project_from_tree(project_ix, false, window, cx);
        }
        if !self.is_ai_assistant_available()
            || self.selected_model.is_none()
            || self.is_any_ai_control_active()
        {
            return;
        }
        let prompt = crate::ai::prompts_store::build_update_translations_prompt(
            self.settings.auto_manage_terminology_loanwords,
        );
        if let Some(ws_ix) = workspace_ix {
            let (prompt_ctx, tool_target, compile_keys) =
                self.build_workspace_ai_scope(ws_ix, None);
            if tool_target.is_some() {
                self.start_ai_turn_with_scope(
                    prompt,
                    prompt_ctx,
                    tool_target,
                    compile_keys,
                    window,
                    cx,
                );
            }
        } else if let Some((ctx, handle)) = self.build_project_context_for(project_ix)
            && let Some(proj) = self.model.projects.get(project_ix)
        {
            let session_key = canonical_config_key(&proj.config_path);
            self.start_ai_turn_with_scope(
                prompt,
                Some(AiPromptContext::Project(ctx)),
                Some(ToolTarget::Project(handle)),
                vec![session_key],
                window,
                cx,
            );
        }
    }

    pub(super) fn start_ai_turn(
        &mut self,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.has_active_ai_scope() {
            return;
        }
        let (prompt_ctx, tool_target, compile_keys) = self.build_active_ai_scope();
        self.start_ai_turn_with_scope(prompt, prompt_ctx, tool_target, compile_keys, window, cx);
    }

    pub(super) fn start_ai_turn_with_scope(
        &mut self,
        prompt: String,
        prompt_ctx: Option<AiPromptContext>,
        tool_target: Option<ToolTarget>,
        compile_keys: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if compile_keys.is_empty() || self.is_any_ai_control_active() {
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

        let custom_system = load_system_prompt_from(self.prompts_editor.read(cx).system_path());
        self.custom_system_prompt = custom_system.clone();
        let system = system_prompt_for_scope_with_custom(prompt_ctx.as_ref(), Some(&custom_system));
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

        let transcript_scope = prompt_ctx.as_ref().map(|ctx| match ctx {
            AiPromptContext::Project(p) => {
                let root = match tool_target.as_ref() {
                    Some(ToolTarget::Project(h)) => h.root_dir.display().to_string(),
                    _ => self
                        .model
                        .active_project()
                        .map(|proj| proj.root_dir.display().to_string())
                        .unwrap_or_default(),
                };
                crate::ai::transcript::TranscriptScope::Project {
                    name: p.project_name.clone(),
                    root,
                }
            }
            AiPromptContext::Workspace(w) => {
                let root = self
                    .model
                    .active_workspace_summary_ix
                    .and_then(|ix| self.model.workspaces.get(ix))
                    .map(|ws| ws.root_dir.display().to_string())
                    .unwrap_or_default();
                crate::ai::transcript::TranscriptScope::Workspace {
                    name: w.workspace_name.clone(),
                    root,
                    project_count: w.projects.len(),
                }
            }
        });
        let transcript_ctx = crate::ai::transcript::TranscriptContext {
            logger: self.ai_transcript_logger.clone(),
            session_id: self.ai_session.session_id.clone(),
            turn_id: polyglot_lib::new_uuid_v4(),
            kind: crate::ai::transcript::TranscriptKind::Chat,
            model: model_spec.clone(),
            scope: transcript_scope,
        };
        self.ai_session.active_transcript_ctx = Some(transcript_ctx.clone());

        let (tx, mut rx) = mpsc::unbounded_channel::<TurnChannelMsg>();
        self.sync_ai_chat_list_and_scroll_to_end();
        let client = self.ai_client.clone();
        let model_for_task = model_spec.clone();
        let max_tool_rounds = self.settings.ai_max_tool_rounds;
        let tokio_handle = self.tokio_rt.spawn(async move {
            let mut history = history_snapshot;
            let tx_events = tx.clone();
            crate::ai::agent::run_turn_for_target_with_transcript(
                &client,
                &model_for_task,
                system,
                &mut history,
                tool_target,
                max_tool_rounds,
                Some(transcript_ctx),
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

    pub(super) fn spawn_ai_duration_timer(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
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

    pub(super) fn tick_ai_duration(&self, cx: &mut Context<Self>) -> bool {
        if self.ai_session.streaming {
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(super) fn handle_ai_turn_msg(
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

    pub(super) fn sync_ai_chat_list_and_scroll_to_end(&self) {
        let count = self.ai_session.entries.len();
        let current = self.ai_chat_list_state.item_count();
        if current != count {
            self.ai_chat_list_state.splice(0..current, count);
        } else if count > 0 {
            self.ai_chat_list_state.remeasure_items((count - 1)..count);
        }
        self.ai_chat_list_state.scroll_to_end();
    }

    pub(super) fn apply_tool_ui_effect(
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

    pub(super) fn stop_active_ai_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_ai_session(true, window, cx);
    }

    pub(super) fn finish_ai_session(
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
            let active_tx_ctx = session.active_transcript_ctx.take();
            if stopped_by_user {
                mark_running_tools_aborted(session);
                if let Some(tx_ctx) = active_tx_ctx {
                    tx_ctx.record(crate::ai::transcript::TranscriptEvent::TurnEnd {
                        status: crate::ai::transcript::TranscriptTurnStatus::Stopped,
                        error: None,
                        total_usage: turn_usage.map(crate::ai::transcript::TranscriptUsage::from),
                        duration_ms: turn_elapsed.map_or(0, |d| d.as_millis() as u64),
                    });
                }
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

    pub(super) fn clear_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_session.streaming {
            self.finish_ai_session(true, window, cx);
        }
        self.ai_session.session_id = polyglot_lib::new_uuid_v4();
        self.ai_session.active_transcript_ctx = None;
        self.ai_session.entries = vec![ChatEntry::Welcome];
        self.ai_session.history.clear();
        self.ai_session.session_usage = TokenUsage::default();
        self.ai_session.session_duration = Duration::ZERO;
        self.ai_session.current_turn_usage = TokenUsage::default();
        self.ai_session.current_turn_started_at = None;
        cx.notify();
    }
}
