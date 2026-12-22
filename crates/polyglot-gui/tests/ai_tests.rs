//! Integration tests: ai_tests.

use anyhow::Result;
use genai::adapter::AdapterKind;
use genai::chat::{
    ChatMessage, ChatOptions, ChatRequest, ChatStreamEvent, MessageContent, StreamChunk, StreamEnd,
    ToolCall, ToolChunk, Usage,
};
use keyring_core::{CredentialStore, Entry, Error as KeyringError};
use polyglot_gui::ai::MAX_TOOL_ROUNDS;
use polyglot_gui::ai::agent::{
    AgentEvent, AgentStream, ChatStreamer, TokenUsage, build_chat_options, format_compact_tokens,
    format_exact_tokens, format_turn_duration, run_turn_with_streamer,
};
use polyglot_gui::ai::keystore::{
    KEYRING_SERVICE, KEYRING_USER, KeySource, KeyStore, SecretValue, api_key_urn,
};
use polyglot_gui::ai::prompt::{
    AiPromptContext, ProjectContext, WorkspacePromptContext, build_auto_translate_project_prompt,
    build_auto_translate_workspace_prompt, system_prompt, system_prompt_for_scope,
};
use polyglot_gui::ai::providers::{
    detect_available_providers, model_spec, provider_label_from_spec,
};
use polyglot_gui::ai::tools::{
    NamedProjectHandle, ProjectHandle, ToolTarget, ToolUiEffect, execute_tool,
    execute_tool_for_target, tool_definitions_for_target,
};
use polyglot_gui::workspace_model::create_sample_project_with_format;
use polyglot_lib::{GlossaryPromptSummary, SourceFormat, TargetFormat};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------------------
// ai::agent tests
// ---------------------------------------------------------------------------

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
        let events = self
            .rounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or_default();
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
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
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
    let headers: HashMap<&str, &str> = or_opts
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
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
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

    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------
// ai::keystore tests
// ---------------------------------------------------------------------------

#[test]
fn keystore_mock_roundtrip_and_env_precedence() {
    let mock_store: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
    let ks = KeyStore::from_store(mock_store.clone());
    assert!(ks.is_available());
    assert!(ks.backend_error().is_none());

    let env_with_openai = |name: &str| -> Option<String> {
        (name == "OPENAI_API_KEY").then(|| "env-openai-key".to_string())
    };

    // Initially: OPENAI comes from env, ANTHROPIC is absent.
    assert_eq!(
        ks.resolve_key("OPENAI_API_KEY", env_with_openai),
        Some(("env-openai-key".to_string(), KeySource::Env))
    );
    assert_eq!(
        ks.key_source("ANTHROPIC_API_KEY", env_with_openai),
        KeySource::None
    );

    // Save both keys to keyring -> keyring takes priority over env.
    ks.set_key("OPENAI_API_KEY", "  kr-openai-key  ").unwrap();
    ks.set_key("ANTHROPIC_API_KEY", "kr-anthropic-key").unwrap();
    ks.set_secret(
        "urn:polyglot:sync:signing-key",
        SecretValue::Bytes(vec![0xde, 0xad, 0xbe, 0xef]),
    )
    .unwrap();
    assert_eq!(
        ks.resolve_key("OPENAI_API_KEY", env_with_openai),
        Some(("kr-openai-key".to_string(), KeySource::Keyring))
    );
    assert_eq!(
        ks.get_keyring_key_for_adapter(AdapterKind::Anthropic),
        Some("kr-anthropic-key".to_string())
    );

    // Verify the underlying keyring entry is valid postcard under user = "keystore".
    let raw_entry = Entry::new_in_store(&mock_store, KEYRING_SERVICE, KEYRING_USER).unwrap();
    let raw_bytes = raw_entry.get_secret().unwrap();
    let decoded: HashMap<String, SecretValue> = postcard::from_bytes(&raw_bytes).unwrap();
    assert_eq!(
        decoded.get("urn:polyglot:ai:api-key:OPENAI_API_KEY"),
        Some(&SecretValue::Text("kr-openai-key".to_string()))
    );
    assert_eq!(
        decoded.get("urn:polyglot:sync:signing-key"),
        Some(&SecretValue::Bytes(vec![0xde, 0xad, 0xbe, 0xef]))
    );

    // Re-opening from the same backing store reloads persisted secrets.
    let reloaded = KeyStore::from_store(mock_store.clone());
    assert_eq!(
        reloaded.get_keyring_key("OPENAI_API_KEY").as_deref(),
        Some("kr-openai-key")
    );
    assert_eq!(
        reloaded.get_keyring_key("ANTHROPIC_API_KEY").as_deref(),
        Some("kr-anthropic-key")
    );
    assert_eq!(
        reloaded.get_secret("urn:polyglot:sync:signing-key"),
        Some(SecretValue::Bytes(vec![0xde, 0xad, 0xbe, 0xef]))
    );

    // Removing OPENAI falls back to env; removing all entries deletes the keyring entry.
    reloaded.remove_key("OPENAI_API_KEY").unwrap();
    assert_eq!(
        reloaded.resolve_key("OPENAI_API_KEY", env_with_openai),
        Some(("env-openai-key".to_string(), KeySource::Env))
    );
    reloaded.remove_key("ANTHROPIC_API_KEY").unwrap();
    reloaded
        .remove_secret("urn:polyglot:sync:signing-key")
        .unwrap();
    let entry = Entry::new_in_store(&mock_store, KEYRING_SERVICE, KEYRING_USER).unwrap();
    assert!(matches!(entry.get_secret(), Err(KeyringError::NoEntry)));
}

#[test]
fn api_key_urn_rejects_non_text_secret() {
    let mock_store: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
    let ks = KeyStore::from_store(mock_store.clone());

    let err = ks
        .set_secret(
            &api_key_urn("OPENAI_API_KEY"),
            SecretValue::Bytes(vec![1, 2, 3]),
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("SecretValue::Text"),
        "unexpected error: {err}"
    );
    assert!(ks.get_keyring_key("OPENAI_API_KEY").is_none());

    // Corrupted payload with Bytes under an API key URN must fail on load.
    let invalid_map = HashMap::from([(
        api_key_urn("OPENAI_API_KEY"),
        SecretValue::Bytes(vec![9, 9, 9]),
    )]);
    let bytes = postcard::to_stdvec(&invalid_map).unwrap();
    let entry = Entry::new_in_store(&mock_store, KEYRING_SERVICE, KEYRING_USER).unwrap();
    entry.set_secret(&bytes).unwrap();

    let reloaded = KeyStore::from_store(mock_store);
    assert!(reloaded.backend_error().is_some());
    assert!(reloaded.get_keyring_key("OPENAI_API_KEY").is_none());
}

#[test]
fn shared_keystore_reuses_instance_and_propagates_updates_across_windows() {
    let slot: Mutex<Option<Arc<KeyStore>>> = Mutex::new(None);
    let mock_store: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
    let mut init_calls = 0usize;

    let window1 = KeyStore::get_or_init_shared(&slot, || {
        init_calls += 1;
        Ok((mock_store.clone(), false))
    });
    let window2 = KeyStore::get_or_init_shared(&slot, || {
        init_calls += 1;
        Ok((mock_store.clone(), false))
    });

    assert_eq!(init_calls, 1, "platform store should only be opened once");
    assert!(
        Arc::ptr_eq(&window1, &window2),
        "windows must share the same KeyStore instance"
    );

    window1.set_key("OPENAI_API_KEY", "shared-secret").unwrap();
    assert_eq!(
        window2.get_keyring_key("OPENAI_API_KEY").as_deref(),
        Some("shared-secret")
    );

    window2.remove_key("OPENAI_API_KEY").unwrap();
    assert_eq!(window1.get_keyring_key("OPENAI_API_KEY"), None);
}

// ---------------------------------------------------------------------------
// ai::prompt tests
// ---------------------------------------------------------------------------

fn sample_ctx(format: SourceFormat) -> ProjectContext {
    ProjectContext {
        project_name: "Demo App".to_string(),
        source_format: format,
        source_locale: "en".to_string(),
        locales: vec!["en".to_string(), "es".to_string()],
        source_dir: "locales".to_string(),
        targets: vec![
            ("apple".to_string(), TargetFormat::AppleXcstrings),
            ("fluent".to_string(), TargetFormat::Fluent),
        ],
        active_file: Some("locales/en/app.mf2".to_string()),
        active_locale: Some("en".to_string()),
        glossary_summary: GlossaryPromptSummary {
            protected_terms: vec!["Polyglot".to_string()],
            total_protected_count: 1,
            ..GlossaryPromptSummary::default()
        },
    }
}

#[test]
fn system_prompt_matches_source_format() {
    let mf2 = system_prompt(Some(&sample_ctx(SourceFormat::IcuV2)));
    assert!(mf2.contains("ICU MessageFormat 2 (.mf2)"));
    assert!(mf2.contains(".match $count"));
    assert!(mf2.contains("Demo App"));
    assert!(mf2.contains("en, es"));
    assert!(mf2.contains("locales/en/app.mf2"));
    assert!(mf2.contains("Glossary Invariants"));
    assert!(mf2.contains("`Polyglot`"));
    assert!(!mf2.contains("Project Fluent (.ftl) Syntax Guide"));

    let mut flt_ctx = sample_ctx(SourceFormat::Fluent);
    flt_ctx.active_file = Some("locales/en/app.ftl".to_string());
    let flt = system_prompt(Some(&flt_ctx));
    assert!(flt.contains("Project Fluent (.ftl)"));
    assert!(flt.contains("*[other]"));
    assert!(flt.contains("locales/en/app.ftl"));
    assert!(!flt.contains("ICU MessageFormat 2 (.mf2) Syntax Guide"));

    let none = system_prompt(None);
    assert!(none.contains("No localization project is currently open"));
}

#[test]
fn workspace_system_prompt_and_auto_translate_prompts_include_projects_and_locales() {
    let ws = WorkspacePromptContext {
        workspace_name: "Mono".to_string(),
        projects: vec![
            sample_ctx(SourceFormat::IcuV2),
            ProjectContext {
                project_name: "CLI".to_string(),
                ..sample_ctx(SourceFormat::Fluent)
            },
        ],
    };
    let sys = system_prompt_for_scope(Some(&AiPromptContext::Workspace(ws)));
    assert!(sys.contains("Mono"));
    assert!(sys.contains("Demo App"));
    assert!(sys.contains("CLI"));
    assert!(sys.contains("ICU MessageFormat 2 (.mf2) Syntax Guide"));
    assert!(sys.contains("Project Fluent (.ftl) Syntax Guide"));
    assert!(sys.contains("`project` parameter"));

    let single_prompt = build_auto_translate_project_prompt("Demo App", "en", "fr");
    assert!(single_prompt.contains("Demo App"));
    assert!(single_prompt.contains("French (`fr`)"));
    assert!(single_prompt.contains("compile_project"));

    let ws_prompt = build_auto_translate_workspace_prompt(
        "Mono",
        "ja",
        &[
            ("Demo App".to_string(), "en".to_string()),
            ("CLI".to_string(), "en".to_string()),
        ],
    );
    assert!(ws_prompt.contains("Mono"));
    assert!(ws_prompt.contains("Demo App"));
    assert!(ws_prompt.contains("CLI"));
    assert!(ws_prompt.contains("Japanese (`ja`)"));
}

// ---------------------------------------------------------------------------
// ai::providers tests
// ---------------------------------------------------------------------------

#[test]
fn detects_providers_from_keystore_and_env() {
    let store = keyring_core::mock::Store::new().unwrap();
    let ks = Arc::new(KeyStore::from_store(store));

    // No keys anywhere -> empty list.
    let empty = detect_available_providers(&ks, |_| None);
    assert!(empty.is_empty());

    // Add Anthropic in keyring, OpenAI + Gemini in env, and empty GROQ in env.
    ks.set_key("ANTHROPIC_API_KEY", "sk-ant-test").unwrap();
    let env_fn = |name: &str| match name {
        "OPENAI_API_KEY" => Some("sk-openai-test".to_string()),
        "GEMINI_API_KEY" => Some("gem-test".to_string()),
        "GROQ_API_KEY" => Some("   ".to_string()),
        _ => None,
    };

    let found = detect_available_providers(&ks, env_fn);
    let kinds: Vec<AdapterKind> = found.iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        vec![
            AdapterKind::Gemini,
            AdapterKind::OpenAI,
            AdapterKind::Anthropic
        ]
    );
}

#[test]
fn model_spec_namespacing() {
    let claude = model_spec(AdapterKind::Anthropic, "claude-sonnet-4-5");
    assert_eq!(claude, "anthropic::claude-sonnet-4-5");
    assert_eq!(
        AdapterKind::from_model(&claude).unwrap(),
        AdapterKind::Anthropic
    );

    let gpt4o = model_spec(AdapterKind::OpenAI, "gpt-4o-mini");
    assert_eq!(gpt4o, "openai::gpt-4o-mini");
    assert_eq!(
        AdapterKind::from_model(&gpt4o).unwrap(),
        AdapterKind::OpenAI
    );

    let gpt5 = model_spec(AdapterKind::OpenAI, "gpt-5");
    assert_eq!(gpt5, "openai_resp::gpt-5");
    assert_eq!(
        AdapterKind::from_model(&gpt5).unwrap(),
        AdapterKind::OpenAIResp
    );

    let open_router = model_spec(AdapterKind::OpenRouter, "openai/gpt-4.1");
    assert_eq!(open_router, "open_router::openai/gpt-4.1");
    assert_eq!(
        AdapterKind::from_model(&open_router).unwrap(),
        AdapterKind::OpenRouter
    );
    assert_eq!(
        provider_label_from_spec(&open_router).as_deref(),
        Some("OpenRouter")
    );
}

// ---------------------------------------------------------------------------
// ai::tools tests
// ---------------------------------------------------------------------------

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_else(|e| panic!("system clock before UNIX_EPOCH: {e}"))
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("polyglot-ai-tools-{tag}-{nanos}"));
        if let Err(err) = std::fs::create_dir_all(&dir) {
            panic!("failed to create temp dir {}: {err}", dir.display());
        }
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_call(name: &str, args: Value) -> ToolCall {
    ToolCall {
        call_id: "call_1".to_string(),
        fn_name: name.to_string(),
        fn_arguments: args,
        thought_signatures: None,
    }
}

#[tokio::test]
async fn locale_tools_and_write_sandbox() {
    let tmp = TempDir::new("sandbox");
    let cfg_path = create_sample_project_with_format(&tmp.0, SourceFormat::IcuV2).unwrap();
    let handle = ProjectHandle::new(tmp.0.clone(), cfg_path, SourceFormat::IcuV2);

    // 1. list_existing_locales
    let existing = execute_tool(&handle, &make_call("list_existing_locales", json!({}))).await;
    assert!(existing.ok);
    let parsed: Value = serde_json::from_str(&existing.content).unwrap();
    assert_eq!(parsed["source_locale"], "en");

    // 2. list_supported_locales with and without query
    let all_supported =
        execute_tool(&handle, &make_call("list_supported_locales", json!({}))).await;
    assert!(all_supported.ok);
    let all_v: Value = serde_json::from_str(&all_supported.content).unwrap();
    assert!(all_v["count"].as_u64().unwrap() > 100);

    let filtered = execute_tool(
        &handle,
        &make_call("list_supported_locales", json!({ "query": "french" })),
    )
    .await;
    assert!(filtered.ok);
    assert!(filtered.content.contains("fr-CA"));

    // 3. add_locale rejects invalid BCP 47 and canonicalizes valid tags
    let bad_loc = execute_tool(
        &handle,
        &make_call("add_locale", json!({ "locale": "xx-ZZ" })),
    )
    .await;
    assert!(!bad_loc.ok);

    let added = execute_tool(
        &handle,
        &make_call("add_locale", json!({ "locale": "fr-ca" })),
    )
    .await;
    assert!(added.ok, "add_locale failed: {}", added.content);
    let added_v: Value = serde_json::from_str(&added.content).unwrap();
    assert_eq!(added_v["locale"], "fr-CA");
    assert!(tmp.0.join("locales/fr-CA").is_dir());

    // 4. Sandbox rejects traversal, absolute paths, wrong extensions, outside source_dir, invalid TOML
    for (path, content) in [
        ("../escape.mf2", "hi = Hello"),
        ("/tmp/abs.mf2", "hi = Hello"),
        ("locales/fr-CA/bad.ftl", "hi = Hello"),
        ("README.md", "# nope"),
        ("polyglot.toml", "not valid [ toml"),
    ] {
        let res = execute_tool(
            &handle,
            &make_call(
                "write_source_file",
                json!({ "path": path, "content": content }),
            ),
        )
        .await;
        assert!(!res.ok, "expected sandbox rejection for '{path}'");
    }

    // 5. Valid write inside source_dir succeeds and can be read back
    let ok_write = execute_tool(
        &handle,
        &make_call(
            "write_source_file",
            json!({
                "path": "locales/fr-CA/app.mf2",
                "content": "app-title = Bonjour\n"
            }),
        ),
    )
    .await;
    assert!(ok_write.ok, "valid write failed: {}", ok_write.content);

    let read_back = execute_tool(
        &handle,
        &make_call(
            "read_source_file",
            json!({ "path": "locales/fr-CA/app.mf2" }),
        ),
    )
    .await;
    assert!(read_back.ok);
    assert!(read_back.content.contains("app-title = Bonjour"));
}

#[tokio::test]
async fn compile_tool_reports_diagnostics_for_mf2_and_fluent() {
    for (format, bad_file, bad_content, good_content) in [
        (
            SourceFormat::IcuV2,
            "locales/en/broken.mf2",
            "bad-key = {{ unclosed\n",
            "good-key = Hello {$name}\n",
        ),
        (
            SourceFormat::Fluent,
            "locales/en/broken.ftl",
            "bad-key = { $unclosed\n",
            "good-key = Hello { $name }\n",
        ),
    ] {
        let tmp = TempDir::new(&format!("{format:?}"));
        let cfg_path = create_sample_project_with_format(&tmp.0, format).unwrap();
        let handle = ProjectHandle::new(tmp.0.clone(), cfg_path, format);

        let w_bad = execute_tool(
            &handle,
            &make_call(
                "write_source_file",
                json!({ "path": bad_file, "content": bad_content }),
            ),
        )
        .await;
        assert!(w_bad.ok);

        let c_bad = execute_tool(&handle, &make_call("compile_project", json!({}))).await;
        assert!(!c_bad.ok, "expected compile error for {format:?}");
        let v: Value = serde_json::from_str(&c_bad.content).unwrap();
        assert_eq!(v["ok"], false);
        assert!(v["errors"].as_u64().unwrap() >= 1);
        assert_eq!(v["diagnostics"][0]["severity"], "error");
        assert_eq!(v["diagnostics"][0]["code"], "E001");
        assert_eq!(v["diagnostics"][0]["file"], bad_file);

        let w_good = execute_tool(
            &handle,
            &make_call(
                "write_source_file",
                json!({ "path": bad_file, "content": good_content }),
            ),
        )
        .await;
        assert!(w_good.ok);

        let c_good = execute_tool(&handle, &make_call("compile_project", json!({}))).await;
        assert!(
            c_good.ok,
            "expected clean compile after fix: {}",
            c_good.content
        );
        assert!(matches!(
            c_good.ui_effect,
            Some(ToolUiEffect::CompileFinished { .. })
        ));
    }
}

#[tokio::test]
async fn workspace_target_routes_tools_to_matching_project_and_rejects_unknown() {
    let tmp_a = TempDir::new("ws-a");
    let cfg_a = create_sample_project_with_format(&tmp_a.0, SourceFormat::IcuV2).unwrap();
    let tmp_b = TempDir::new("ws-b");
    let cfg_b = create_sample_project_with_format(&tmp_b.0, SourceFormat::Fluent).unwrap();

    let target = ToolTarget::Workspace {
        projects: vec![
            NamedProjectHandle {
                name: "Alpha".to_string(),
                handle: ProjectHandle::new(tmp_a.0.clone(), cfg_a.clone(), SourceFormat::IcuV2),
            },
            NamedProjectHandle {
                name: "Beta".to_string(),
                handle: ProjectHandle::new(tmp_b.0.clone(), cfg_b.clone(), SourceFormat::Fluent),
            },
        ],
    };

    let defs = tool_definitions_for_target(&target);
    assert_eq!(defs.len(), 11);

    let ws_status =
        execute_tool_for_target(&target, &make_call("get_project_status", json!({}))).await;
    assert!(
        ws_status.ok,
        "workspace status failed: {}",
        ws_status.content
    );
    let ws_json: Value = serde_json::from_str(&ws_status.content).unwrap();
    assert_eq!(ws_json["project_count"], 2);
    assert_eq!(ws_json["projects"].as_array().map(Vec::len), Some(2));
    assert_eq!(ws_json["total_errors"], 0);

    let alpha_status = execute_tool_for_target(
        &target,
        &make_call("get_project_status", json!({ "project": "Alpha" })),
    )
    .await;
    assert!(
        alpha_status.ok,
        "Alpha status failed: {}",
        alpha_status.content
    );
    assert!(alpha_status.summary.starts_with("[Alpha] "));
    let alpha_json: Value = serde_json::from_str(&alpha_status.content).unwrap();
    assert_eq!(alpha_json["error_count"], 0);
    assert!(alpha_json["locales"].is_array());

    let missing =
        execute_tool_for_target(&target, &make_call("list_existing_locales", json!({}))).await;
    assert!(!missing.ok);

    let ok_b = execute_tool_for_target(
        &target,
        &make_call("compile_project", json!({ "project": "Beta" })),
    )
    .await;
    assert!(ok_b.ok, "compile Beta failed: {}", ok_b.content);
    assert!(ok_b.summary.starts_with("[Beta] "));
    assert_eq!(
        ok_b.ui_effect.as_ref().map(ToolUiEffect::config_path),
        Some(cfg_b.as_path())
    );
}

// ---------------------------------------------------------------------------
// ai::prompts_store & custom system prompt composition tests
// ---------------------------------------------------------------------------

#[test]
fn system_prompt_markdown_roundtrip_and_html_comment_stripping() {
    use polyglot_gui::ai::prompts_store::{
        CustomSystemPrompt, SystemPromptMode, default_system_prompt_markdown,
        parse_system_prompt_markdown, serialize_system_prompt_markdown,
    };

    // Starter template has only frontmatter + HTML comment, so effective instructions are empty.
    let starter = parse_system_prompt_markdown(&default_system_prompt_markdown());
    assert_eq!(starter.mode, SystemPromptMode::Append);
    assert!(!starter.has_instructions());

    // Append mode round-trip with multi-paragraph Markdown + HTML comment ignored.
    let raw = "---\nmode: append\n---\n\n<!-- hidden note -->\nUse formal French.\n\nKeep brand names verbatim.\n";
    let parsed = parse_system_prompt_markdown(raw);
    assert_eq!(parsed.mode, SystemPromptMode::Append);
    assert_eq!(
        parsed.instructions,
        "Use formal French.\n\nKeep brand names verbatim."
    );
    let serialized = serialize_system_prompt_markdown(&parsed);
    assert_eq!(parse_system_prompt_markdown(&serialized), parsed);

    // Replace mode round-trip.
    let replace = CustomSystemPrompt {
        mode: SystemPromptMode::Replace,
        instructions: "You are a concise translator.".to_string(),
    };
    let rep_md = serialize_system_prompt_markdown(&replace);
    assert!(rep_md.starts_with("---\nmode: replace\n---"));
    assert_eq!(parse_system_prompt_markdown(&rep_md), replace);

    // Missing frontmatter defaults to Append.
    let plain = parse_system_prompt_markdown("Always prefer active voice.");
    assert_eq!(plain.mode, SystemPromptMode::Append);
    assert_eq!(plain.instructions, "Always prefer active voice.");
}

#[test]
fn quick_prompts_markdown_h2_and_bullet_fallback() {
    use polyglot_gui::ai::prompts_store::{
        QuickPromptItem, parse_quick_prompts_markdown, serialize_quick_prompts_markdown,
    };

    let md = "# Quick Prompts\n\n\
        ## Audit Tone\n\
        Review all French strings for formal register.\n\n\
        Check placeholders too.\n\n\
        ## Fix missing keys and compile\n";
    let items = parse_quick_prompts_markdown(md);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].label, "Audit Tone");
    assert_eq!(
        items[0].prompt,
        "Review all French strings for formal register.\n\nCheck placeholders too."
    );
    // Heading-only section uses label as prompt.
    assert_eq!(items[1].label, "Fix missing keys and compile");
    assert_eq!(items[1].prompt, "Fix missing keys and compile");

    let serialized = serialize_quick_prompts_markdown(&items);
    assert_eq!(parse_quick_prompts_markdown(&serialized), items);

    // Plain bullet list fallback when no H2 headings exist.
    let bullets = "- Translate to Japanese\n- Audit plural forms\n";
    let parsed_bullets = parse_quick_prompts_markdown(bullets);
    assert_eq!(
        parsed_bullets,
        vec![
            QuickPromptItem {
                label: "Translate to Japanese".to_string(),
                prompt: "Translate to Japanese".to_string(),
            },
            QuickPromptItem {
                label: "Audit plural forms".to_string(),
                prompt: "Audit plural forms".to_string(),
            },
        ]
    );
}

#[test]
fn system_prompt_for_scope_with_custom_append_and_replace() {
    use polyglot_gui::ai::prompt::system_prompt_for_scope_with_custom;
    use polyglot_gui::ai::prompts_store::{CustomSystemPrompt, SystemPromptMode};

    let base = system_prompt_for_scope_with_custom(None, None);
    assert!(base.contains("Polyglot"));

    let append = CustomSystemPrompt {
        mode: SystemPromptMode::Append,
        instructions: "Always address users politely.".to_string(),
    };
    let appended = system_prompt_for_scope_with_custom(None, Some(&append));
    assert!(appended.starts_with(&base));
    assert!(appended.contains("## Custom Instructions\nAlways address users politely."));

    let replace = CustomSystemPrompt {
        mode: SystemPromptMode::Replace,
        instructions: "Custom full system prompt.".to_string(),
    };
    assert_eq!(
        system_prompt_for_scope_with_custom(None, Some(&replace)),
        "Custom full system prompt."
    );

    // Empty instructions fall back to built-in even in Replace mode.
    let empty_replace = CustomSystemPrompt {
        mode: SystemPromptMode::Replace,
        instructions: "   \n ".to_string(),
    };
    assert_eq!(
        system_prompt_for_scope_with_custom(None, Some(&empty_replace)),
        base
    );
}

#[test]
fn prompt_store_disk_save_load_reset_and_markdown_highlighter() {
    use polyglot_gui::ai::prompts_store::{
        CustomSystemPrompt, QuickPromptItem, SystemPromptMode, effective_quick_prompts,
        load_quick_prompts_from, load_system_prompt_from, reset_prompt_file,
        save_prompt_markdown_to, serialize_quick_prompts_markdown,
        serialize_system_prompt_markdown,
    };
    use polyglot_gui::highlighter::{PolyglotHighlighter, PolyglotLanguage};

    let tmp = TempDir::new("prompts-store");
    let sys_path = tmp.0.join("prompts/system.md");
    let quick_path = tmp.0.join("prompts/quick-prompts.md");

    assert!(!load_system_prompt_from(&sys_path).has_instructions());
    assert!(load_quick_prompts_from(&quick_path).is_none());
    assert_eq!(effective_quick_prompts(None).len(), 5);

    let custom_sys = CustomSystemPrompt {
        mode: SystemPromptMode::Append,
        instructions: "Use British spelling.".to_string(),
    };
    save_prompt_markdown_to(&sys_path, &serialize_system_prompt_markdown(&custom_sys))
        .expect("save system.md");
    assert_eq!(load_system_prompt_from(&sys_path), custom_sys);

    let custom_quick = vec![QuickPromptItem {
        label: "Check UK English".to_string(),
        prompt: "Audit en-GB spelling across all files.".to_string(),
    }];
    save_prompt_markdown_to(
        &quick_path,
        &serialize_quick_prompts_markdown(&custom_quick),
    )
    .expect("save quick-prompts.md");
    assert_eq!(load_quick_prompts_from(&quick_path), Some(custom_quick));

    reset_prompt_file(&sys_path).expect("reset system.md");
    reset_prompt_file(&quick_path).expect("reset quick-prompts.md");
    assert!(!sys_path.exists());
    assert!(!quick_path.exists());
    // Resetting a missing file is idempotent.
    reset_prompt_file(&sys_path).expect("idempotent reset");

    // Verify PolyglotLanguage::Markdown highlighting produces tokens.
    assert_eq!(
        PolyglotLanguage::from_source_path(&sys_path),
        PolyglotLanguage::Markdown
    );
    let mut hl = PolyglotHighlighter::new(PolyglotLanguage::Markdown);
    hl.retokenize("---\nmode: append\n---\n\n## Heading\nUse **bold** and `code`.\n");
    assert!(!hl.tokens().is_empty());
}

#[tokio::test]
async fn ai_document_tools_and_scoped_compile() {
    use polyglot_gui::ai::tools::describe_tool_call;

    let tmp = TempDir::new("ai-doc-tools");
    let root = tmp.0.clone();
    std::fs::create_dir_all(root.join("locales/en/prompts")).expect("mkdir en");
    std::fs::create_dir_all(root.join("locales/fr/prompts")).expect("mkdir fr");
    let config_path = root.join("polyglot.toml");
    std::fs::write(
        &config_path,
        r#"[project]
name = "doc-ai"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "web"
format = "i18next"
output = "build/json"

[[targets]]
id = "docs"
format = "documents"
output = "build/docs"
"#,
    )
    .expect("write config");
    std::fs::write(root.join("locales/en/app.mf2"), "greeting = Hello\n").expect("en mf2");
    std::fs::write(root.join("locales/fr/app.mf2"), "greeting = Bonjour\n").expect("fr mf2");
    std::fs::write(
        root.join("locales/en/prompts/system.md"),
        "# System\nBe concise.\n",
    )
    .expect("en system.md");

    let handle = ProjectHandle::new(root.clone(), config_path.clone(), SourceFormat::IcuV2);
    let single_target = ToolTarget::Project(handle.clone());
    let ws_target = ToolTarget::Workspace {
        projects: vec![NamedProjectHandle {
            name: "doc-ai".to_string(),
            handle: handle.clone(),
        }],
    };

    // Tool definitions include the new document tools in both single and workspace modes.
    for target in [&single_target, &ws_target] {
        let defs = tool_definitions_for_target(target);
        let names: Vec<&str> = defs.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"list_documents"));
        assert!(names.contains(&"read_document"));
        assert!(names.contains(&"write_document"));
    }

    assert!(
        describe_tool_call("list_documents", &json!({"locale": "fr"}))
            .to_lowercase()
            .contains("document")
    );
    assert!(
        describe_tool_call(
            "read_document",
            &json!({"locale": "fr", "path": "prompts/system.md"})
        )
        .contains("prompts/system.md")
    );
    assert!(
        describe_tool_call(
            "write_document",
            &json!({"locale": "fr", "path": "prompts/system.md"})
        )
        .contains("prompts/system.md")
    );
    assert!(
        describe_tool_call("compile_project", &json!({"scope": "documents"})).contains("documents")
    );

    // 1. list_documents
    let list_out = execute_tool(&handle, &make_call("list_documents", json!({}))).await;
    assert!(list_out.ok, "list_documents error: {}", list_out.content);
    let list_json: Value = serde_json::from_str(&list_out.content).expect("list json");
    assert_eq!(list_json["source_locale"], "en");
    assert_eq!(list_json["total_source_documents"], 1);
    let locales_arr = list_json["locales"].as_array().expect("locales array");
    assert_eq!(locales_arr.len(), 2);

    // 2. read_document (missing in fr, with include_source = true)
    let read_missing = execute_tool(
        &handle,
        &make_call(
            "read_document",
            json!({
                "locale": "fr",
                "path": "prompts/system.md",
                "include_source": true
            }),
        ),
    )
    .await;
    assert!(read_missing.ok);
    let read_missing_json: Value = serde_json::from_str(&read_missing.content).expect("read json");
    assert_eq!(read_missing_json["exists"], false);
    assert!(
        read_missing_json["source_content"]
            .as_str()
            .is_some_and(|s| s.contains("Be concise."))
    );

    // 3. write_document error cases (bad extension, traversal)
    let bad_ext = execute_tool(
        &handle,
        &make_call(
            "write_document",
            json!({
                "locale": "fr",
                "path": "app.mf2",
                "content": "greeting = Salut"
            }),
        ),
    )
    .await;
    assert!(!bad_ext.ok);

    let traversal = execute_tool(
        &handle,
        &make_call(
            "write_document",
            json!({
                "locale": "fr",
                "path": "../escape.md",
                "content": "bad"
            }),
        ),
    )
    .await;
    assert!(!traversal.ok);

    // 4. write_document valid call (via workspace target)
    let write_out = execute_tool_for_target(
        &ws_target,
        &make_call(
            "write_document",
            json!({
                "project": "doc-ai",
                "locale": "fr",
                "path": "prompts/system.md",
                "content": "# Système\nSoyez concis.\n"
            }),
        ),
    )
    .await;
    assert!(write_out.ok, "write_document error: {}", write_out.content);
    assert!(matches!(
        &write_out.ui_effect,
        Some(ToolUiEffect::ProjectFilesChanged { modified_path: Some(p), .. })
            if p.ends_with("fr/prompts/system.md")
    ));
    assert_eq!(
        std::fs::read_to_string(root.join("locales/fr/prompts/system.md")).expect("read fr doc"),
        "# Système\nSoyez concis.\n"
    );

    // 5. read_document now returns exists: true with translated content, origin = "ai", updated_at
    let read_ok = execute_tool(
        &handle,
        &make_call(
            "read_document",
            json!({"locale": "fr", "path": "prompts/system.md"}),
        ),
    )
    .await;
    assert!(read_ok.ok);
    let read_ok_json: Value = serde_json::from_str(&read_ok.content).expect("read ok json");
    assert_eq!(read_ok_json["exists"], true);
    assert_eq!(read_ok_json["state"], "translated");
    assert_eq!(read_ok_json["origin"], "ai");
    assert!(read_ok_json["updated_at"].as_i64().is_some());
    assert!(
        read_ok_json["content"]
            .as_str()
            .is_some_and(|s| s.contains("Soyez concis."))
    );

    // 6. get_project_status returns separate documents section
    let status_out = execute_tool(&handle, &make_call("get_project_status", json!({}))).await;
    assert!(status_out.ok);
    let status_json: Value = serde_json::from_str(&status_out.content).expect("status json");
    assert_eq!(status_json["documents"]["total_source_documents"], 1);
    let fr_doc = status_json["documents"]["locales"]
        .as_array()
        .expect("doc locales")
        .iter()
        .find(|l| l["locale"] == "fr")
        .expect("fr doc status");
    assert_eq!(fr_doc["translated_count"], 1);
    assert_eq!(fr_doc["stale_count"], 0);
    assert_eq!(fr_doc["missing_count"], 0);

    // 6b. Modify source document -> fr/prompts/system.md becomes stale in list_documents,
    //     read_document and get_project_status.
    std::fs::write(
        root.join("locales/en/prompts/system.md"),
        "# System\nBe concise and always cite sources.\n",
    )
    .expect("update en system.md");
    let stale_list = execute_tool(
        &handle,
        &make_call(
            "list_documents",
            json!({"locale": "fr", "states": ["stale"]}),
        ),
    )
    .await;
    assert!(stale_list.ok);
    let stale_list_json: Value = serde_json::from_str(&stale_list.content).expect("stale list");
    assert_eq!(stale_list_json["locales"][0]["stale_count"], 1);
    assert_eq!(
        stale_list_json["locales"][0]["documents"][0]["state"],
        "stale"
    );
    assert_eq!(
        stale_list_json["locales"][0]["documents"][0]["origin"],
        "ai"
    );

    let read_stale = execute_tool(
        &handle,
        &make_call(
            "read_document",
            json!({"locale": "fr", "path": "prompts/system.md"}),
        ),
    )
    .await;
    assert!(read_stale.ok);
    let read_stale_json: Value = serde_json::from_str(&read_stale.content).expect("read stale");
    assert_eq!(read_stale_json["state"], "stale");

    let stale_status_out = execute_tool(&handle, &make_call("get_project_status", json!({}))).await;
    assert!(stale_status_out.ok);
    let stale_status_json: Value =
        serde_json::from_str(&stale_status_out.content).expect("stale status");
    let fr_stale_doc = stale_status_json["documents"]["locales"]
        .as_array()
        .expect("doc locales")
        .iter()
        .find(|l| l["locale"] == "fr")
        .expect("fr stale doc status");
    assert_eq!(fr_stale_doc["stale_count"], 1);

    // 7. Scoped compile_project: messages, documents, all, and invalid scope
    let msg_compile = execute_tool(
        &handle,
        &make_call("compile_project", json!({"scope": "messages"})),
    )
    .await;
    assert!(msg_compile.ok);
    let msg_json: Value = serde_json::from_str(&msg_compile.content).expect("msg compile json");
    assert_eq!(msg_json["scope"], "messages");
    if let Some(ToolUiEffect::CompileFinished { report, .. }) = &msg_compile.ui_effect {
        assert_eq!(report.targets.len(), 1);
        assert_eq!(report.targets[0].format, TargetFormat::I18next);
    } else {
        panic!("expected CompileFinished effect for messages scope");
    }

    let doc_compile = execute_tool(
        &handle,
        &make_call("compile_project", json!({"scope": "documents"})),
    )
    .await;
    assert!(doc_compile.ok);
    let doc_json: Value = serde_json::from_str(&doc_compile.content).expect("doc compile json");
    assert_eq!(doc_json["scope"], "documents");
    if let Some(ToolUiEffect::CompileFinished { report, .. }) = &doc_compile.ui_effect {
        assert_eq!(report.targets.len(), 1);
        assert_eq!(report.targets[0].format, TargetFormat::Documents);
    } else {
        panic!("expected CompileFinished effect for documents scope");
    }

    let all_compile = execute_tool(
        &handle,
        &make_call("compile_project", json!({"scope": "all"})),
    )
    .await;
    assert!(all_compile.ok);
    let all_json: Value = serde_json::from_str(&all_compile.content).expect("all compile json");
    assert_eq!(all_json["scope"], "all");
    if let Some(ToolUiEffect::CompileFinished { report, .. }) = &all_compile.ui_effect {
        assert_eq!(report.targets.len(), 2);
    } else {
        panic!("expected CompileFinished effect for all scope");
    }

    let bad_scope = execute_tool(
        &handle,
        &make_call("compile_project", json!({"scope": "bogus"})),
    )
    .await;
    assert!(!bad_scope.ok);

    // 8. System prompt mentions separate message and document tools when a project is active.
    let prompt_text = system_prompt(Some(&sample_ctx(SourceFormat::IcuV2)));
    assert!(prompt_text.contains("list_documents"));
    assert!(prompt_text.contains("write_document"));
}

struct MockSingleShotChat {
    response: polyglot_gui::ai::quick_translate::SingleShotResponse,
    calls: std::sync::atomic::AtomicUsize,
}

impl polyglot_gui::ai::quick_translate::SingleShotChat for MockSingleShotChat {
    fn exec_tool_call<'a>(
        &'a self,
        _model_spec: &'a str,
        _chat_req: genai::chat::ChatRequest,
        _options: &'a genai::chat::ChatOptions,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = anyhow::Result<polyglot_gui::ai::quick_translate::SingleShotResponse>,
                > + Send
                + 'a,
        >,
    > {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let resp = self.response.clone();
        Box::pin(async move { Ok(resp) })
    }
}

#[tokio::test]
async fn quick_translate_prompt_parser_validation_and_mock_client() {
    use polyglot_gui::ai::quick_translate::{
        QuickTranslateRequest, SUBMIT_TRANSLATIONS_TOOL_NAME, SingleShotResponse,
        build_quick_translate_request, parse_quick_translate_tool_response,
        quick_translate_message_with, split_provider_and_model,
    };
    use polyglot_gui::settings::GuiSettings;

    // Default setting is opt-in (false).
    let settings = GuiSettings::default();
    assert!(!settings.auto_translate_message_editor);

    // Provider/model splitting for cloud and local specs.
    assert_eq!(
        split_provider_and_model("anthropic::claude-3-5-haiku"),
        ("Anthropic".to_string(), "claude-3-5-haiku".to_string())
    );
    assert_eq!(
        split_provider_and_model("ollama::qwen2.5:7b"),
        ("Ollama (Local)".to_string(), "qwen2.5:7b".to_string())
    );

    let req = QuickTranslateRequest {
        key: "welcome".to_string(),
        source_format: SourceFormat::IcuV2,
        source_locale: "en".to_string(),
        source_value: "Welcome to Polyglot, {$name}!".to_string(),
        target_locales: vec!["fr".to_string(), "de".to_string(), "id".to_string()],
        protected_terms: vec!["Polyglot".to_string()],
    };

    // Prompt exposes ONLY the single dedicated submit_translations tool with human-readable locales.
    let chat_req = build_quick_translate_request(&req);
    let sys = chat_req.system.as_deref().unwrap_or("");
    assert!(sys.contains("ICU MessageFormat 2"));
    assert!(sys.contains(SUBMIT_TRANSLATIONS_TOOL_NAME));
    let tools = chat_req.tools.as_deref().unwrap_or(&[]);
    assert_eq!(tools.len(), 1, "only submit_translations should be exposed");
    assert_eq!(tools[0].name, SUBMIT_TRANSLATIONS_TOOL_NAME.into());

    // Tool call with accidental `key = ` prefix, case-insensitive locale, one invalid syntax and one omitted locale.
    let partial_resp = SingleShotResponse {
        tool_calls: vec![genai::chat::ToolCall {
            call_id: "call_1".to_string(),
            fn_name: SUBMIT_TRANSLATIONS_TOOL_NAME.to_string(),
            fn_arguments: serde_json::json!({
                "translations": {
                    "FR": "welcome = Bienvenue sur Polyglot, {$name} !",
                    "de": "{{{ broken syntax"
                },
                "identical_locales": ["FR"]
            }),
            thought_signatures: None,
        }],
        text: None,
    };
    let parsed =
        parse_quick_translate_tool_response(&req, &partial_resp).expect("should parse valid");
    assert_eq!(
        parsed.translations,
        vec![(
            "fr".to_string(),
            "Bienvenue sur Polyglot, {$name} !".to_string()
        )]
    );
    assert_eq!(parsed.skipped.len(), 1);
    assert_eq!(parsed.skipped[0].0, "de");
    assert_eq!(parsed.missing, vec!["id".to_string()]);
    assert_eq!(parsed.identical_locales, vec!["fr".to_string()]);

    // Plain-text response without tool call returns explicit Err (no raw-JSON fallback).
    let text_only = SingleShotResponse {
        tool_calls: Vec::new(),
        text: Some(r#"{"fr": "Bienvenue"}"#.to_string()),
    };
    let text_err = parse_quick_translate_tool_response(&req, &text_only)
        .expect_err("plain text without tool call must return an error");
    assert!(text_err.contains(SUBMIT_TRANSLATIONS_TOOL_NAME));

    // SingleShotChat mock completes all locales in a single tool call.
    let mock = MockSingleShotChat {
        response: SingleShotResponse {
            tool_calls: vec![genai::chat::ToolCall {
                call_id: "call_2".to_string(),
                fn_name: SUBMIT_TRANSLATIONS_TOOL_NAME.to_string(),
                fn_arguments: serde_json::json!({
                    "translations": {
                        "fr": "Bienvenue sur Polyglot, {$name} !",
                        "de": "Willkommen bei Polyglot, {$name}!",
                        "id": "Selamat datang di Polyglot, {$name}!"
                    }
                }),
                thought_signatures: None,
            }],
            text: None,
        },
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let result = quick_translate_message_with(&mock, "openai::gpt-4o-mini", &req)
        .await
        .expect("single-call translation should succeed");
    assert_eq!(mock.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(result.translations.len(), 3);
    assert!(result.skipped.is_empty());
    assert!(result.missing.is_empty());
}

#[tokio::test]
async fn get_translation_diff_validates_locale_and_states_and_canonicalizes_tags() {
    let tmp = TempDir::new("diff-tool-validation");
    let root = tmp.0.as_path();
    std::fs::create_dir_all(root.join("locales/en")).unwrap();
    std::fs::create_dir_all(root.join("locales/pt-BR")).unwrap();
    let cfg_path = root.join("polyglot.toml");
    std::fs::write(
        &cfg_path,
        r#"version = 1

[project]
name = "Tool Validation Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "pt-br"]
source_dir = "locales"
"#,
    )
    .unwrap();
    std::fs::write(root.join("locales/en/ui.mf2"), "hello = Hello\n").unwrap();
    std::fs::write(root.join("locales/pt-BR/ui.mf2"), "hello = Hello\n").unwrap();

    let handle = ProjectHandle {
        root_dir: root.to_path_buf(),
        config_path: cfg_path,
        source_format: SourceFormat::IcuV2,
    };

    // Unconfigured locale returns explicit error.
    let bad_loc = execute_tool(
        &handle,
        &ToolCall {
            call_id: "1".to_string(),
            fn_name: "get_translation_diff".to_string(),
            fn_arguments: json!({ "locale": "de" }),
            thought_signatures: None,
        },
    )
    .await;
    assert!(!bad_loc.ok);
    assert!(
        bad_loc.content.contains("not configured"),
        "expected 'not configured', got: {}",
        bad_loc.content
    );

    // Source locale returns explicit error.
    let src_loc = execute_tool(
        &handle,
        &ToolCall {
            call_id: "2".to_string(),
            fn_name: "get_translation_diff".to_string(),
            fn_arguments: json!({ "locale": "en" }),
            thought_signatures: None,
        },
    )
    .await;
    assert!(!src_loc.ok);
    assert!(src_loc.content.contains("source locale"));

    // Invalid `states` value returns explicit error instead of silent fallback.
    let bad_states = execute_tool(
        &handle,
        &ToolCall {
            call_id: "3".to_string(),
            fn_name: "get_translation_diff".to_string(),
            fn_arguments: json!({ "locale": "pt-br", "states": ["bogus_state"] }),
            thought_signatures: None,
        },
    )
    .await;
    assert!(!bad_states.ok);
    assert!(bad_states.content.contains("bogus_state"));

    // Lowercase "pt-br" canonicalizes to "pt-BR" and supports limit: 0 counts-only.
    let ok_diff = execute_tool(
        &handle,
        &ToolCall {
            call_id: "4".to_string(),
            fn_name: "get_translation_diff".to_string(),
            fn_arguments: json!({ "locale": "pt-br", "limit": 0 }),
            thought_signatures: None,
        },
    )
    .await;
    assert!(ok_diff.ok, "got: {}", ok_diff.content);
    let parsed: serde_json::Value = serde_json::from_str(&ok_diff.content).unwrap();
    assert_eq!(parsed["target_locale"], "pt-BR");
    assert_eq!(parsed["untranslated_count"], 1);
    assert_eq!(parsed["items"].as_array().unwrap().len(), 0);
}

#[test]
fn ai_transcript_logger_deduplicates_system_prompt_per_session_and_prunes_old_files() {
    use polyglot_gui::ai::transcript::{
        AiTranscriptLogger, TRANSCRIPT_SCHEMA_VERSION, TranscriptContext, TranscriptEvent,
        TranscriptKind, TranscriptRecord, TranscriptScope, prune_transcript_files_older_than,
    };

    let base = std::env::temp_dir().join(format!(
        "polyglot-transcript-logger-test-{}",
        polyglot_lib::new_uuid_v4()
    ));
    let dir = base.join("transcripts");
    let logger = AiTranscriptLogger::new(Some(dir.clone()), true, 30);

    // System prompt is returned once per session_id unless its content changes.
    assert_eq!(
        logger.take_system_prompt_if_new("sess-1", "System prompt v1"),
        Some("System prompt v1".to_string())
    );
    assert_eq!(
        logger.take_system_prompt_if_new("sess-1", "System prompt v1"),
        None
    );
    assert_eq!(
        logger.take_system_prompt_if_new("sess-1", "System prompt v2"),
        Some("System prompt v2".to_string())
    );
    assert_eq!(
        logger.take_system_prompt_if_new("sess-2", "System prompt v1"),
        Some("System prompt v1".to_string())
    );

    let ctx = TranscriptContext {
        logger: logger.clone(),
        session_id: "sess-1".to_string(),
        turn_id: "turn-1".to_string(),
        kind: TranscriptKind::Chat,
        model: "openai::gpt-4o-mini".to_string(),
        scope: Some(TranscriptScope::Project {
            name: "Demo".to_string(),
            root: "/tmp/demo".to_string(),
        }),
    };
    ctx.record(TranscriptEvent::TurnStart {
        system_prompt: Some("System prompt v1".to_string()),
        user_prompt: "Translate\nmultiline".to_string(),
        history_len: 0,
        tool_count: 5,
    });

    // Disabling the logger suppresses further writes.
    logger.set_enabled(false);
    assert!(!logger.is_enabled());
    assert_eq!(logger.take_system_prompt_if_new("sess-3", "Ignored"), None);
    ctx.record(TranscriptEvent::TurnStart {
        system_prompt: None,
        user_prompt: "Should not be written".to_string(),
        history_len: 1,
        tool_count: 5,
    });

    let today_file = dir.join(format!("{}.jsonl", polyglot_lib::utc_today_date_string()));
    let content = std::fs::read_to_string(&today_file).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 1);
    let rec: TranscriptRecord = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(rec.v, TRANSCRIPT_SCHEMA_VERSION);
    assert_eq!(rec.session_id, "sess-1");
    assert_eq!(rec.turn_id, "turn-1");
    assert_eq!(rec.kind, TranscriptKind::Chat);
    assert_eq!(rec.model, "openai::gpt-4o-mini");

    // Pruning removes only YYYY-MM-DD.jsonl files strictly older than the cutoff.
    std::fs::write(dir.join("2020-01-01.jsonl"), "{}\n").unwrap();
    std::fs::write(dir.join("2025-06-15.jsonl"), "{}\n").unwrap();
    std::fs::write(dir.join("notes.txt"), "keep me").unwrap();
    let removed = prune_transcript_files_older_than(&dir, "2025-01-01");
    assert_eq!(removed, 1);
    assert!(!dir.join("2020-01-01.jsonl").exists());
    assert!(dir.join("2025-06-15.jsonl").exists());
    assert!(dir.join("notes.txt").exists());
    assert!(today_file.exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn ai_transcript_records_streaming_agent_turn_and_quick_translate_events() {
    use polyglot_gui::ai::agent::run_turn_with_streamer_for_target_with_transcript;
    use polyglot_gui::ai::quick_translate::{
        QuickTranslateRequest, SUBMIT_TRANSLATIONS_TOOL_NAME, SingleShotChat, SingleShotResponse,
        quick_translate_message_with_transcript,
    };
    use polyglot_gui::ai::transcript::{
        AiTranscriptLogger, TranscriptContext, TranscriptEvent, TranscriptKind, TranscriptRecord,
        TranscriptScope, TranscriptTurnStatus,
    };

    let base = std::env::temp_dir().join(format!(
        "polyglot-transcript-e2e-test-{}",
        polyglot_lib::new_uuid_v4()
    ));
    let dir = base.join("transcripts");
    let logger = AiTranscriptLogger::new(Some(dir.clone()), true, 30);

    // 1. Streaming agent loop (two turns in the same session -> system_prompt logged only on turn 1).
    let streamer = ScriptedStreamer::new(vec![
        vec![
            ChatStreamEvent::Start,
            ChatStreamEvent::Chunk(StreamChunk {
                content: "Bonjour!".to_string(),
            }),
            ChatStreamEvent::End(StreamEnd {
                captured_usage: Some(Usage {
                    prompt_tokens: Some(42),
                    completion_tokens: Some(7),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        ],
        vec![
            ChatStreamEvent::Start,
            ChatStreamEvent::Chunk(StreamChunk {
                content: "Merci!".to_string(),
            }),
            ChatStreamEvent::End(StreamEnd::default()),
        ],
    ]);

    let mut history = vec![ChatMessage::user("Say hello in French")];
    let ctx1 = TranscriptContext {
        logger: logger.clone(),
        session_id: "chat-sess-1".to_string(),
        turn_id: "turn-1".to_string(),
        kind: TranscriptKind::Chat,
        model: "openai::gpt-4o-mini".to_string(),
        scope: Some(TranscriptScope::Project {
            name: "Demo".to_string(),
            root: "/tmp/demo".to_string(),
        }),
    };
    run_turn_with_streamer_for_target_with_transcript(
        &streamer,
        "openai::gpt-4o-mini",
        "You are a translator.".to_string(),
        &mut history,
        None,
        8,
        Some(ctx1),
        |_| {},
    )
    .await;

    history.push(ChatMessage::user("Now say thanks"));
    let ctx2 = TranscriptContext {
        logger: logger.clone(),
        session_id: "chat-sess-1".to_string(),
        turn_id: "turn-2".to_string(),
        kind: TranscriptKind::Chat,
        model: "openai::gpt-4o-mini".to_string(),
        scope: None,
    };
    run_turn_with_streamer_for_target_with_transcript(
        &streamer,
        "openai::gpt-4o-mini",
        "You are a translator.".to_string(),
        &mut history,
        None,
        8,
        Some(ctx2),
        |_| {},
    )
    .await;

    // 2. Quick-translate single-shot call (success + error).
    struct MockQuickChat(Result<SingleShotResponse, String>);
    impl SingleShotChat for MockQuickChat {
        fn exec_tool_call<'a>(
            &'a self,
            _model_spec: &'a str,
            _chat_req: ChatRequest,
            _options: &'a ChatOptions,
        ) -> Pin<Box<dyn Future<Output = anyhow::Result<SingleShotResponse>> + Send + 'a>> {
            let res = self.0.clone();
            Box::pin(async move { res.map_err(|e| anyhow::anyhow!(e)) })
        }
    }

    let ok_chat = MockQuickChat(Ok(SingleShotResponse {
        tool_calls: vec![ToolCall {
            call_id: "qt-1".to_string(),
            fn_name: SUBMIT_TRANSLATIONS_TOOL_NAME.to_string(),
            fn_arguments: json!({ "translations": { "fr": "Fichier" } }),
            thought_signatures: None,
        }],
        text: None,
    }));
    let req = QuickTranslateRequest {
        key: "menu-file".to_string(),
        source_format: polyglot_lib::SourceFormat::IcuV2,
        source_locale: "en".to_string(),
        source_value: "File".to_string(),
        target_locales: vec!["fr".to_string()],
        protected_terms: Vec::new(),
    };
    let qt_ctx_ok = TranscriptContext {
        logger: logger.clone(),
        session_id: "qt-sess-1".to_string(),
        turn_id: "qt-turn-1".to_string(),
        kind: TranscriptKind::QuickTranslate,
        model: "openai::gpt-4o-mini".to_string(),
        scope: None,
    };
    let res = quick_translate_message_with_transcript(
        &ok_chat,
        "openai::gpt-4o-mini",
        &req,
        Some(qt_ctx_ok),
    )
    .await;
    assert!(res.is_ok());

    let err_chat = MockQuickChat(Err("rate limited".to_string()));
    let qt_ctx_err = TranscriptContext {
        logger: logger.clone(),
        session_id: "qt-sess-1".to_string(),
        turn_id: "qt-turn-2".to_string(),
        kind: TranscriptKind::QuickTranslate,
        model: "openai::gpt-4o-mini".to_string(),
        scope: None,
    };
    let err_res = quick_translate_message_with_transcript(
        &err_chat,
        "openai::gpt-4o-mini",
        &req,
        Some(qt_ctx_err),
    )
    .await;
    assert!(err_res.is_err());

    let today_file = dir.join(format!("{}.jsonl", polyglot_lib::utc_today_date_string()));
    let records: Vec<TranscriptRecord> = std::fs::read_to_string(&today_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();

    // 3 records per chat turn (turn_start, model_round, turn_end) * 2 + 2 records per quick_translate * 2 = 10.
    assert_eq!(records.len(), 10);

    // Turn 1 includes system_prompt; Turn 2 omits it because session_id + prompt match.
    match &records[0].event {
        TranscriptEvent::TurnStart {
            system_prompt,
            user_prompt,
            ..
        } => {
            assert_eq!(system_prompt.as_deref(), Some("You are a translator."));
            assert_eq!(user_prompt, "Say hello in French");
        }
        other => panic!("expected TurnStart, got {other:?}"),
    }
    match &records[2].event {
        TranscriptEvent::TurnEnd {
            status,
            total_usage,
            ..
        } => {
            assert_eq!(*status, TranscriptTurnStatus::Completed);
            assert_eq!(total_usage.map(|u| u.input_tokens), Some(42));
        }
        other => panic!("expected TurnEnd, got {other:?}"),
    }
    match &records[3].event {
        TranscriptEvent::TurnStart { system_prompt, .. } => {
            assert_eq!(system_prompt, &None);
        }
        other => panic!("expected second TurnStart, got {other:?}"),
    }
    // Quick-translate turn 1 includes system_prompt; turn 2 in same session omits it and logs error.
    match &records[6].event {
        TranscriptEvent::QuickTranslateRequest { system_prompt, .. } => {
            assert!(system_prompt.is_some());
        }
        other => panic!("expected QuickTranslateRequest, got {other:?}"),
    }
    match &records[8].event {
        TranscriptEvent::QuickTranslateRequest { system_prompt, .. } => {
            assert!(system_prompt.is_none());
        }
        other => panic!("expected second QuickTranslateRequest, got {other:?}"),
    }
    match &records[9].event {
        TranscriptEvent::QuickTranslateResponse { status, error, .. } => {
            assert_eq!(status, "error");
            assert_eq!(error.as_deref(), Some("rate limited"));
        }
        other => panic!("expected QuickTranslateResponse error, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&base);
}
