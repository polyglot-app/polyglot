//! Streaming AI localization agent loop built on `genai::Client::exec_chat_stream`.

use crate::ai::tools::{
    ProjectHandle, ToolTarget, ToolUiEffect, describe_tool_call, execute_tool_for_target,
    tool_definitions_for_target,
};
use crate::ai::transcript::{
    TranscriptContext, TranscriptEvent, TranscriptToolCall, TranscriptTurnStatus, TranscriptUsage,
};
use crate::ai::{MAX_TOOL_ROUNDS, clamp_tool_rounds};
use anyhow::Result;
use futures::{Stream, StreamExt};
use genai::Client;
use genai::adapter::AdapterKind;
use genai::chat::{
    ChatMessage, ChatOptions, ChatRequest, ChatStreamEvent, ToolCall, ToolResponse, Usage,
};
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

/// Normalized token usage counts reported by the LLM provider for a round, turn, or session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub reasoning_tokens: u64,
}

impl TokenUsage {
    /// Extracts normalized token counts from a `genai::chat::Usage` payload.
    /// Returns `None` when no positive input or output token count was reported.
    pub fn from_genai(usage: &Usage) -> Option<Self> {
        let input_tokens = usage
            .prompt_tokens
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0);
        let output_tokens = usage
            .completion_tokens
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0);
        let cached_tokens = usage
            .prompt_tokens_details
            .as_ref()
            .and_then(|d| d.cached_tokens)
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0);
        let reasoning_tokens = usage
            .completion_tokens_details
            .as_ref()
            .and_then(|d| d.reasoning_tokens)
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0);

        if input_tokens == 0 && output_tokens == 0 {
            return None;
        }
        Some(Self {
            input_tokens,
            output_tokens,
            cached_tokens,
            reasoning_tokens,
        })
    }

    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    pub fn is_empty(&self) -> bool {
        self.input_tokens == 0 && self.output_tokens == 0
    }

    pub fn add_assign(&mut self, other: Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cached_tokens = self.cached_tokens.saturating_add(other.cached_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
    }
}

/// Formats a token count compactly for inline UI display (`842`, `12.4k`, `1.25M`).
pub fn format_compact_tokens(count: u64) -> String {
    if count < 1_000 {
        count.to_string()
    } else if count < 1_000_000 {
        let tenths = (count + 50) / 100;
        if tenths.is_multiple_of(10) {
            format!("{}k", tenths / 10)
        } else {
            format!("{}.{}k", tenths / 10, tenths % 10)
        }
    } else {
        let hundredths = (count + 5_000) / 10_000;
        if hundredths.is_multiple_of(100) {
            format!("{}M", hundredths / 100)
        } else {
            format!("{}.{:02}M", hundredths / 100, hundredths % 100)
        }
    }
}

/// Formats an exact token count with ASCII comma thousands separators for tooltips (`12,430`).
pub fn format_exact_tokens(count: u64) -> String {
    let digits = count.to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats an AI turn or session duration concisely (`420ms`, `3.2s`, `1m 14s`).
pub fn format_turn_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis < 1_000 {
        format!("{millis}ms")
    } else if millis < 60_000 {
        let tenths = (millis + 50) / 100;
        format!("{}.{}s", tenths / 10, tenths % 10)
    } else {
        let total_secs = (millis + 500) / 1_000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        if secs == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m {secs}s")
        }
    }
}

/// Live events emitted by [`run_turn_with_streamer`] back to the GUI thread.
#[derive(Debug, Clone)]
pub enum AgentEvent {
    /// A new assistant streaming segment has started.
    StreamStarted,
    /// Incremental text token chunk from the model.
    TextDelta(String),
    /// Model began emitting a tool call while still streaming.
    ToolCallDetected { call_id: String, name: String },
    /// Local tool execution is starting.
    ToolStarted {
        call_id: String,
        name: String,
        summary: String,
    },
    /// Local tool execution finished (with optional deterministic UI state sync).
    ToolFinished {
        call_id: String,
        name: String,
        summary: String,
        ok: bool,
        detail: Option<String>,
        ui_effect: Option<ToolUiEffect>,
    },
    /// Token usage reported by the provider at the end of a streaming round.
    UsageReported(TokenUsage),
    /// The agent hit [`MAX_TOOL_ROUNDS`] before reaching a text-only reply.
    RoundLimitReached,
    /// Turn completed cleanly.
    TurnFinished,
    /// Unrecoverable transport/API error.
    Failed(String),
}

/// Boxed stream of `genai` chat stream events.
pub type AgentStream = Pin<Box<dyn Stream<Item = Result<ChatStreamEvent>> + Send>>;

/// Abstraction over `genai::Client::exec_chat_stream` enabling deterministic unit tests.
pub trait ChatStreamer: Send + Sync {
    fn stream_chat<'a>(
        &'a self,
        model_spec: &'a str,
        chat_req: ChatRequest,
        options: &'a ChatOptions,
    ) -> Pin<Box<dyn Future<Output = Result<AgentStream>> + Send + 'a>>;
}

impl ChatStreamer for Client {
    fn stream_chat<'a>(
        &'a self,
        model_spec: &'a str,
        chat_req: ChatRequest,
        options: &'a ChatOptions,
    ) -> Pin<Box<dyn Future<Output = Result<AgentStream>> + Send + 'a>> {
        Box::pin(async move {
            let response = self
                .exec_chat_stream(model_spec, chat_req, Some(options))
                .await?;
            let mapped = response
                .stream
                .map(|item| item.map_err(anyhow::Error::from));
            Ok(Box::pin(mapped) as AgentStream)
        })
    }
}

/// Runs a full streaming assistant turn using a real `genai::Client` for a single project.
#[allow(dead_code)]
pub async fn run_turn(
    client: &Client,
    model_spec: &str,
    system: String,
    history: &mut Vec<ChatMessage>,
    project: Option<ProjectHandle>,
    on_event: impl FnMut(AgentEvent),
) {
    run_turn_for_target(
        client,
        model_spec,
        system,
        history,
        project.map(ToolTarget::Project),
        MAX_TOOL_ROUNDS,
        on_event,
    )
    .await;
}

/// Runs a full streaming assistant turn using a real `genai::Client` for a project or workspace.
pub async fn run_turn_for_target(
    client: &Client,
    model_spec: &str,
    system: String,
    history: &mut Vec<ChatMessage>,
    target: Option<ToolTarget>,
    max_tool_rounds: usize,
    on_event: impl FnMut(AgentEvent),
) {
    run_turn_with_streamer_for_target_with_transcript(
        client,
        model_spec,
        system,
        history,
        target,
        max_tool_rounds,
        None,
        on_event,
    )
    .await;
}

/// Runs a full streaming assistant turn with optional persistent transcript logging.
#[allow(clippy::too_many_arguments)]
pub async fn run_turn_for_target_with_transcript(
    client: &Client,
    model_spec: &str,
    system: String,
    history: &mut Vec<ChatMessage>,
    target: Option<ToolTarget>,
    max_tool_rounds: usize,
    transcript: Option<TranscriptContext>,
    on_event: impl FnMut(AgentEvent),
) {
    run_turn_with_streamer_for_target_with_transcript(
        client,
        model_spec,
        system,
        history,
        target,
        max_tool_rounds,
        transcript,
        on_event,
    )
    .await;
}

const POLYGLOT_APP_NAME: &str = "Polyglot";
const POLYGLOT_REPO_URL: &str = env!("CARGO_PKG_REPOSITORY");

/// Builds default `genai` chat options for `model_spec`, including OpenRouter attribution headers.
#[doc(hidden)]
pub fn build_chat_options(model_spec: &str) -> ChatOptions {
    let mut chat_options = ChatOptions::default()
        .with_capture_content(true)
        .with_capture_tool_calls(true)
        .with_capture_reasoning_content(true)
        .with_capture_usage(true);

    let is_open_router = model_spec
        .split_once("::")
        .and_then(|(ns, _)| AdapterKind::from_lower_str(ns))
        == Some(AdapterKind::OpenRouter);
    if is_open_router {
        chat_options = chat_options.with_extra_headers([
            ("HTTP-Referer", POLYGLOT_REPO_URL),
            ("X-OpenRouter-Title", POLYGLOT_APP_NAME),
            ("X-Title", POLYGLOT_APP_NAME),
        ]);
    }

    chat_options
}

/// Core streaming + tool-calling loop for a single project (used by tests).
#[allow(dead_code)]
pub async fn run_turn_with_streamer(
    streamer: &dyn ChatStreamer,
    model_spec: &str,
    system: String,
    history: &mut Vec<ChatMessage>,
    project: Option<ProjectHandle>,
    on_event: impl FnMut(AgentEvent),
) {
    run_turn_with_streamer_for_target(
        streamer,
        model_spec,
        system,
        history,
        project.map(ToolTarget::Project),
        MAX_TOOL_ROUNDS,
        on_event,
    )
    .await;
}

/// Core streaming + tool-calling loop, generic over [`ChatStreamer`] for offline unit testing.
pub async fn run_turn_with_streamer_for_target(
    streamer: &dyn ChatStreamer,
    model_spec: &str,
    system: String,
    history: &mut Vec<ChatMessage>,
    target: Option<ToolTarget>,
    max_tool_rounds: usize,
    on_event: impl FnMut(AgentEvent),
) {
    run_turn_with_streamer_for_target_with_transcript(
        streamer,
        model_spec,
        system,
        history,
        target,
        max_tool_rounds,
        None,
        on_event,
    )
    .await;
}

/// Core streaming + tool-calling loop with optional persistent transcript logging.
#[allow(clippy::too_many_arguments, clippy::cognitive_complexity)]
pub async fn run_turn_with_streamer_for_target_with_transcript(
    streamer: &dyn ChatStreamer,
    model_spec: &str,
    system: String,
    history: &mut Vec<ChatMessage>,
    target: Option<ToolTarget>,
    max_tool_rounds: usize,
    transcript: Option<TranscriptContext>,
    mut on_event: impl FnMut(AgentEvent),
) {
    let tools = target.as_ref().map(tool_definitions_for_target);
    let max_rounds = clamp_tool_rounds(max_tool_rounds);
    let turn_started = Instant::now();
    let mut total_usage = TokenUsage::default();

    if let Some(ref tx_ctx) = transcript {
        let user_prompt = latest_user_prompt_text(history);
        let system_prompt = tx_ctx.take_system_prompt_if_new(&system);
        tx_ctx.record(TranscriptEvent::TurnStart {
            system_prompt,
            user_prompt,
            history_len: history.len().saturating_sub(1),
            tool_count: tools.as_ref().map_or(0, Vec::len),
        });
    }

    // Enable content, tool-call, and reasoning capture so `StreamEnd::into_assistant_message_for_tool_use`
    // preserves Gemini thought signatures and Anthropic signed thinking blocks across tool rounds.
    let chat_options = build_chat_options(model_spec);

    for round_ix in 0..max_rounds {
        let round_num = round_ix + 1;
        let round_started = Instant::now();
        let mut req = ChatRequest::from_messages(history.clone()).with_system(system.clone());
        if let Some(ref defs) = tools {
            req = req.with_tools(defs.clone());
        }

        let mut stream = match streamer.stream_chat(model_spec, req, &chat_options).await {
            Ok(s) => s,
            Err(err) => {
                let msg = err.to_string();
                record_turn_end(
                    transcript.as_ref(),
                    TranscriptTurnStatus::Failed,
                    Some(msg.clone()),
                    total_usage,
                    turn_started,
                );
                on_event(AgentEvent::Failed(msg));
                return;
            }
        };

        let mut stream_started = false;
        let mut streamed_text = String::new();
        let mut detected_calls: HashSet<String> = HashSet::new();
        let mut stream_end = None;

        while let Some(item) = stream.next().await {
            match item {
                Ok(ChatStreamEvent::Start) => {
                    if !stream_started {
                        stream_started = true;
                        on_event(AgentEvent::StreamStarted);
                    }
                }
                Ok(ChatStreamEvent::Chunk(chunk)) => {
                    if !stream_started {
                        stream_started = true;
                        on_event(AgentEvent::StreamStarted);
                    }
                    if !chunk.content.is_empty() {
                        streamed_text.push_str(&chunk.content);
                        on_event(AgentEvent::TextDelta(chunk.content));
                    }
                }
                Ok(ChatStreamEvent::ToolCallChunk(chunk)) => {
                    let tc = &chunk.tool_call;
                    if !tc.fn_name.is_empty() && detected_calls.insert(tc.call_id.clone()) {
                        on_event(AgentEvent::ToolCallDetected {
                            call_id: tc.call_id.clone(),
                            name: tc.fn_name.clone(),
                        });
                    }
                }
                Ok(
                    ChatStreamEvent::ReasoningChunk(_)
                    | ChatStreamEvent::ThoughtSignatureChunk(_)
                    | ChatStreamEvent::Heartbeat,
                ) => {}
                Ok(ChatStreamEvent::End(end)) => {
                    stream_end = Some(end);
                }
                Err(err) => {
                    let msg = err.to_string();
                    record_turn_end(
                        transcript.as_ref(),
                        TranscriptTurnStatus::Failed,
                        Some(msg.clone()),
                        total_usage,
                        turn_started,
                    );
                    on_event(AgentEvent::Failed(msg));
                    return;
                }
            }
        }

        let Some(end) = stream_end else {
            if let Some(ref tx_ctx) = transcript {
                tx_ctx.record(TranscriptEvent::ModelRound {
                    round: round_num,
                    assistant_text: streamed_text.clone(),
                    reasoning_text: None,
                    tool_calls: Vec::new(),
                    usage: None,
                    duration_ms: round_started.elapsed().as_millis() as u64,
                });
            }
            if !streamed_text.is_empty() {
                history.push(ChatMessage::assistant(streamed_text));
            }
            record_turn_end(
                transcript.as_ref(),
                TranscriptTurnStatus::Completed,
                None,
                total_usage,
                turn_started,
            );
            on_event(AgentEvent::TurnFinished);
            return;
        };

        let round_usage = end.captured_usage.as_ref().and_then(TokenUsage::from_genai);
        if let Some(usage) = round_usage {
            total_usage.add_assign(usage);
            on_event(AgentEvent::UsageReported(usage));
        }
        let reasoning_text = end
            .captured_reasoning_content
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let tool_calls: Vec<ToolCall> = end
            .captured_tool_calls()
            .map(|calls| calls.into_iter().cloned().collect())
            .unwrap_or_default();

        if !tool_calls.is_empty() {
            if let Some(ref tx_ctx) = transcript {
                tx_ctx.record(TranscriptEvent::ModelRound {
                    round: round_num,
                    assistant_text: streamed_text.clone(),
                    reasoning_text,
                    tool_calls: tool_calls.iter().map(TranscriptToolCall::from).collect(),
                    usage: round_usage.map(TranscriptUsage::from),
                    duration_ms: round_started.elapsed().as_millis() as u64,
                });
            }
            // Preserve thought signatures, reasoning, any preamble text, and tool calls together.
            let assistant_msg = end
                .into_assistant_message_for_tool_use()
                .unwrap_or_else(|| ChatMessage::from(tool_calls.clone()));
            history.push(assistant_msg);

            for tc in tool_calls {
                let start_summary = describe_tool_call(&tc.fn_name, &tc.fn_arguments);
                on_event(AgentEvent::ToolStarted {
                    call_id: tc.call_id.clone(),
                    name: tc.fn_name.clone(),
                    summary: start_summary,
                });

                let tool_started = Instant::now();
                let outcome = match &target {
                    Some(t) => execute_tool_for_target(t, &tc).await,
                    None => crate::ai::tools::ToolOutcome {
                        content: serde_json::json!({
                            "error": "No Polyglot project is open."
                        })
                        .to_string(),
                        ok: false,
                        summary: tc.fn_name.clone(),
                        detail: Some("No Polyglot project is open.".to_string()),
                        ui_effect: None,
                    },
                };

                if let Some(ref tx_ctx) = transcript {
                    tx_ctx.record(TranscriptEvent::ToolResult {
                        round: round_num,
                        call_id: tc.call_id.clone(),
                        fn_name: tc.fn_name.clone(),
                        ok: outcome.ok,
                        summary: outcome.summary.clone(),
                        content: outcome.content.clone(),
                        duration_ms: tool_started.elapsed().as_millis() as u64,
                    });
                }

                on_event(AgentEvent::ToolFinished {
                    call_id: tc.call_id.clone(),
                    name: tc.fn_name.clone(),
                    summary: outcome.summary.clone(),
                    ok: outcome.ok,
                    detail: outcome.detail.clone(),
                    ui_effect: outcome.ui_effect,
                });

                let response = ToolResponse::from_tool_call(&tc, outcome.content);
                history.push(ChatMessage::from(response));
            }

            // Continue into the next streaming round with tool results appended.
            continue;
        }

        let final_text = if !streamed_text.is_empty() {
            streamed_text
        } else {
            let captured = end.captured_into_first_text().unwrap_or_default();
            if !captured.is_empty() {
                if !stream_started {
                    on_event(AgentEvent::StreamStarted);
                }
                on_event(AgentEvent::TextDelta(captured.clone()));
            }
            captured
        };

        if let Some(ref tx_ctx) = transcript {
            tx_ctx.record(TranscriptEvent::ModelRound {
                round: round_num,
                assistant_text: final_text.clone(),
                reasoning_text,
                tool_calls: Vec::new(),
                usage: round_usage.map(TranscriptUsage::from),
                duration_ms: round_started.elapsed().as_millis() as u64,
            });
        }

        if !final_text.is_empty() {
            history.push(ChatMessage::assistant(final_text));
        }
        record_turn_end(
            transcript.as_ref(),
            TranscriptTurnStatus::Completed,
            None,
            total_usage,
            turn_started,
        );
        on_event(AgentEvent::TurnFinished);
        return;
    }

    record_turn_end(
        transcript.as_ref(),
        TranscriptTurnStatus::RoundLimitReached,
        None,
        total_usage,
        turn_started,
    );
    on_event(AgentEvent::RoundLimitReached);
}

fn latest_user_prompt_text(history: &[ChatMessage]) -> String {
    history
        .iter()
        .rev()
        .find(|m| matches!(m.role, genai::chat::ChatRole::User))
        .and_then(|m| m.content.first_text())
        .unwrap_or_default()
        .to_string()
}

fn record_turn_end(
    transcript: Option<&TranscriptContext>,
    status: TranscriptTurnStatus,
    error: Option<String>,
    total_usage: TokenUsage,
    turn_started: Instant,
) {
    if let Some(tx_ctx) = transcript {
        tx_ctx.record(TranscriptEvent::TurnEnd {
            status,
            error,
            total_usage: (!total_usage.is_empty()).then(|| TranscriptUsage::from(total_usage)),
            duration_ms: turn_started.elapsed().as_millis() as u64,
        });
    }
}
