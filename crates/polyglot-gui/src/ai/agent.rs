//! Streaming AI localization agent loop built on `genai::Client::exec_chat_stream`.

use crate::ai::tools::{
    ProjectHandle, ToolTarget, ToolUiEffect, describe_tool_call, execute_tool_for_target,
    tool_definitions_for_target,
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
use std::time::Duration;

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
    run_turn_with_streamer_for_target(
        client,
        model_spec,
        system,
        history,
        target,
        max_tool_rounds,
        on_event,
    )
    .await;
}

const POLYGLOT_APP_NAME: &str = "Polyglot";
const POLYGLOT_REPO_URL: &str = env!("CARGO_PKG_REPOSITORY");

fn build_chat_options(model_spec: &str) -> ChatOptions {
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
    mut on_event: impl FnMut(AgentEvent),
) {
    let tools = target.as_ref().map(tool_definitions_for_target);
    let max_rounds = clamp_tool_rounds(max_tool_rounds);

    // Enable content, tool-call, and reasoning capture so `StreamEnd::into_assistant_message_for_tool_use`
    // preserves Gemini thought signatures and Anthropic signed thinking blocks across tool rounds.
    let chat_options = build_chat_options(model_spec);

    for _round in 0..max_rounds {
        let mut req = ChatRequest::from_messages(history.clone()).with_system(system.clone());
        if let Some(ref defs) = tools {
            req = req.with_tools(defs.clone());
        }

        let mut stream = match streamer.stream_chat(model_spec, req, &chat_options).await {
            Ok(s) => s,
            Err(err) => {
                on_event(AgentEvent::Failed(err.to_string()));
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
                    on_event(AgentEvent::Failed(err.to_string()));
                    return;
                }
            }
        }

        let Some(end) = stream_end else {
            if !streamed_text.is_empty() {
                history.push(ChatMessage::assistant(streamed_text));
            }
            on_event(AgentEvent::TurnFinished);
            return;
        };

        if let Some(usage) = end.captured_usage.as_ref().and_then(TokenUsage::from_genai) {
            on_event(AgentEvent::UsageReported(usage));
        }

        let tool_calls: Vec<ToolCall> = end
            .captured_tool_calls()
            .map(|calls| calls.into_iter().cloned().collect())
            .unwrap_or_default();

        if !tool_calls.is_empty() {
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

        if !final_text.is_empty() {
            history.push(ChatMessage::assistant(final_text));
        }
        on_event(AgentEvent::TurnFinished);
        return;
    }

    on_event(AgentEvent::RoundLimitReached);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_model::create_sample_project_with_format;
    use genai::chat::{MessageContent, StreamChunk, StreamEnd, ToolChunk};
    use polyglot_core::SourceFormat;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Mutex;

    struct ScriptedStreamer {
        rounds: Mutex<VecDeque<Vec<ChatStreamEvent>>>,
    }

    impl ScriptedStreamer {
        fn new(rounds: Vec<Vec<ChatStreamEvent>>) -> Self {
            Self {
                rounds: Mutex::new(rounds.into()),
            }
        }
    }

    impl ChatStreamer for ScriptedStreamer {
        fn stream_chat<'a>(
            &'a self,
            _model_spec: &'a str,
            _chat_req: ChatRequest,
            _options: &'a ChatOptions,
        ) -> Pin<Box<dyn Future<Output = Result<AgentStream>> + Send + 'a>> {
            let events = self.rounds.lock().unwrap().pop_front().unwrap_or_default();
            Box::pin(async move {
                let s = futures::stream::iter(events.into_iter().map(Ok));
                Ok(Box::pin(s) as AgentStream)
            })
        }
    }

    fn end_with_content(content: MessageContent) -> ChatStreamEvent {
        ChatStreamEvent::End(StreamEnd {
            captured_usage: None,
            captured_stop_reason: None,
            captured_content: Some(content),
            captured_reasoning_content: None,
            captured_response_id: None,
        })
    }

    #[tokio::test]
    async fn streaming_agent_loop_with_scripted_chunks() {
        let dir = std::env::temp_dir().join(format!(
            "polyglot-agent-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = create_sample_project_with_format(&dir, SourceFormat::IcuV2).unwrap();
        let handle = ProjectHandle::new(dir.clone(), cfg, SourceFormat::IcuV2);

        let compile_call = ToolCall {
            call_id: "tc_1".to_string(),
            fn_name: "compile_project".to_string(),
            fn_arguments: json!({}),
            thought_signatures: None,
        };

        let streamer = ScriptedStreamer::new(vec![
            // Round 1: preamble text + compile_project tool call
            vec![
                ChatStreamEvent::Start,
                ChatStreamEvent::Chunk(StreamChunk {
                    content: "Checking ".to_string(),
                }),
                ChatStreamEvent::Chunk(StreamChunk {
                    content: "build...".to_string(),
                }),
                ChatStreamEvent::ToolCallChunk(ToolChunk {
                    tool_call: compile_call.clone(),
                }),
                end_with_content(MessageContent::from_parts(vec![
                    genai::chat::ContentPart::from_text("Checking build..."),
                    genai::chat::ContentPart::ToolCall(compile_call),
                ])),
            ],
            // Round 2: final streamed answer
            vec![
                ChatStreamEvent::Start,
                ChatStreamEvent::Chunk(StreamChunk {
                    content: "Compiled ".to_string(),
                }),
                ChatStreamEvent::Chunk(StreamChunk {
                    content: "cleanly!".to_string(),
                }),
                end_with_content(MessageContent::from_text("Compiled cleanly!")),
            ],
        ]);

        let mut history = vec![ChatMessage::user("Check my project")];
        let mut events = Vec::new();

        run_turn_with_streamer(
            &streamer,
            "anthropic::claude-sonnet-4-5",
            "system".to_string(),
            &mut history,
            Some(handle),
            |ev| events.push(ev),
        )
        .await;

        // Verify live event ordering: deltas -> tool detected -> tool started -> tool finished -> final deltas -> done.
        let text_deltas: String = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::TextDelta(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text_deltas, "Checking build...Compiled cleanly!");
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::ToolCallDetected { name, .. } if name == "compile_project"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::ToolFinished {
                name,
                ok: true,
                ui_effect: Some(ToolUiEffect::CompileFinished { .. }),
                ..
            } if name == "compile_project"
        )));
        assert!(matches!(events.last(), Some(AgentEvent::TurnFinished)));
        // History should hold: user, assistant(tool_use), tool(response), assistant(final).
        assert_eq!(history.len(), 4);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn enforces_max_tool_rounds() {
        let mut rounds = Vec::new();
        for i in 0..(MAX_TOOL_ROUNDS + 2) {
            let tc = ToolCall {
                call_id: format!("c_{i}"),
                fn_name: "list_supported_locales".to_string(),
                fn_arguments: json!({ "query": "en" }),
                thought_signatures: None,
            };
            rounds.push(vec![
                ChatStreamEvent::Start,
                end_with_content(MessageContent::from_tool_calls(vec![tc])),
            ]);
        }

        let streamer = ScriptedStreamer::new(rounds);
        let mut history = vec![ChatMessage::user("loop forever")];
        let mut hit_limit = false;

        run_turn_with_streamer(
            &streamer,
            "openai::gpt-4o-mini",
            "system".to_string(),
            &mut history,
            Some(ProjectHandle::new(
                PathBuf::from("."),
                PathBuf::from("./polyglot.toml"),
                SourceFormat::IcuV2,
            )),
            |ev| {
                if matches!(ev, AgentEvent::RoundLimitReached) {
                    hit_limit = true;
                }
            },
        )
        .await;

        assert!(hit_limit);
    }

    #[test]
    fn openrouter_chat_options_include_polyglot_app_attribution_headers() {
        let or_opts = build_chat_options("open_router::deepseek/deepseek-v4.1-flash-1214");
        let headers: std::collections::HashMap<&str, &str> = or_opts
            .extra_headers
            .as_ref()
            .expect("OpenRouter requests must include attribution headers")
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            headers.get("HTTP-Referer"),
            Some(&"https://github.com/polyglot-app/polyglot")
        );
        assert_eq!(headers.get("X-OpenRouter-Title"), Some(&"Polyglot"));
        assert_eq!(headers.get("X-Title"), Some(&"Polyglot"));

        let anthropic_opts = build_chat_options("anthropic::claude-sonnet-4-5");
        assert!(anthropic_opts.extra_headers.is_none());
        assert_eq!(anthropic_opts.capture_usage, Some(true));
    }

    #[test]
    fn token_usage_normalization_and_formatting() {
        assert!(TokenUsage::from_genai(&Usage::default()).is_none());

        let raw = Usage {
            prompt_tokens: Some(1_250),
            completion_tokens: Some(320),
            total_tokens: Some(1_570),
            prompt_tokens_details: Some(genai::chat::PromptTokensDetails {
                cached_tokens: Some(800),
                ..Default::default()
            }),
            completion_tokens_details: Some(genai::chat::CompletionTokensDetails {
                reasoning_tokens: Some(120),
                ..Default::default()
            }),
        };
        let parsed = TokenUsage::from_genai(&raw).expect("non-empty usage");
        assert_eq!(parsed.input_tokens, 1_250);
        assert_eq!(parsed.output_tokens, 320);
        assert_eq!(parsed.cached_tokens, 800);
        assert_eq!(parsed.reasoning_tokens, 120);
        assert_eq!(parsed.total_tokens(), 1_570);

        assert_eq!(format_compact_tokens(0), "0");
        assert_eq!(format_compact_tokens(842), "842");
        assert_eq!(format_compact_tokens(1_000), "1k");
        assert_eq!(format_compact_tokens(12_450), "12.5k");
        assert_eq!(format_compact_tokens(1_250_000), "1.25M");

        assert_eq!(format_exact_tokens(0), "0");
        assert_eq!(format_exact_tokens(999), "999");
        assert_eq!(format_exact_tokens(12_430), "12,430");
        assert_eq!(format_exact_tokens(1_234_567), "1,234,567");

        assert_eq!(format_turn_duration(Duration::from_millis(420)), "420ms");
        assert_eq!(format_turn_duration(Duration::from_millis(3_240)), "3.2s");
        assert_eq!(format_turn_duration(Duration::from_secs(74)), "1m 14s");
        assert_eq!(format_turn_duration(Duration::from_secs(120)), "2m");
    }

    #[tokio::test]
    async fn emits_usage_reported_for_each_streaming_round() {
        let dir = std::env::temp_dir().join(format!(
            "polyglot-agent-usage-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = create_sample_project_with_format(&dir, SourceFormat::IcuV2).unwrap();
        let handle = ProjectHandle::new(dir.clone(), cfg, SourceFormat::IcuV2);

        let compile_call = ToolCall {
            call_id: "tc_usage".to_string(),
            fn_name: "compile_project".to_string(),
            fn_arguments: json!({}),
            thought_signatures: None,
        };

        let streamer = ScriptedStreamer::new(vec![
            vec![
                ChatStreamEvent::Start,
                ChatStreamEvent::End(StreamEnd {
                    captured_usage: Some(Usage {
                        prompt_tokens: Some(500),
                        completion_tokens: Some(80),
                        ..Default::default()
                    }),
                    captured_stop_reason: None,
                    captured_content: Some(MessageContent::from_parts(vec![
                        genai::chat::ContentPart::ToolCall(compile_call),
                    ])),
                    captured_reasoning_content: None,
                    captured_response_id: None,
                }),
            ],
            vec![
                ChatStreamEvent::Start,
                ChatStreamEvent::Chunk(StreamChunk {
                    content: "All good!".to_string(),
                }),
                ChatStreamEvent::End(StreamEnd {
                    captured_usage: Some(Usage {
                        prompt_tokens: Some(700),
                        completion_tokens: Some(40),
                        ..Default::default()
                    }),
                    captured_stop_reason: None,
                    captured_content: Some(MessageContent::from_text("All good!")),
                    captured_reasoning_content: None,
                    captured_response_id: None,
                }),
            ],
        ]);

        let mut history = vec![ChatMessage::user("Check")];
        let mut total = TokenUsage::default();
        let mut usage_events = 0usize;

        run_turn_with_streamer(
            &streamer,
            "openai::gpt-4.1-mini",
            "system".to_string(),
            &mut history,
            Some(handle),
            |ev| {
                if let AgentEvent::UsageReported(u) = ev {
                    usage_events += 1;
                    total.add_assign(u);
                }
            },
        )
        .await;

        assert_eq!(usage_events, 2);
        assert_eq!(total.input_tokens, 1_200);
        assert_eq!(total.output_tokens, 120);
        assert_eq!(total.total_tokens(), 1_320);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
