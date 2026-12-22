//! Fast single-call background AI translation for the Message editor.
//!
//! Translates a single source message into requested target locales in one non-streaming
//! `genai::Client::exec_chat` call using a single dedicated `submit_translations` tool call
//! (with zero other tools and minimal context), while strictly preserving syntax placeholders
//! and protected glossary terms.

use crate::ai::agent::build_chat_options;
use crate::ai::providers::provider_label_from_spec;
use crate::ai::transcript::{TranscriptContext, TranscriptEvent, TranscriptToolCall};
use anyhow::{Context as _, Result};
use genai::Client;
use genai::chat::{ChatMessage, ChatOptions, ChatRequest, Tool, ToolCall};
use polyglot_lib::{SourceFormat, check_single_message_for_preview, find_supported_locale};
use serde_json::json;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Instant;
use tracing::{info, warn};

/// Dedicated tool name exposed to the model for returning structured translations.
pub const SUBMIT_TRANSLATIONS_TOOL_NAME: &str = "submit_translations";

/// Input payload for a single-call background translation of one message across target locales.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickTranslateRequest {
    /// Message key (or `msg.attr` for Fluent attributes).
    pub key: String,
    /// Project source localization format (`IcuV2` or `Fluent`).
    pub source_format: SourceFormat,
    /// Project source BCP 47 locale tag (e.g. `"en"`).
    pub source_locale: String,
    /// Value-only source message body (without `key =` prefix or comments).
    pub source_value: String,
    /// Target BCP 47 locale tags to translate into.
    pub target_locales: Vec<String>,
    /// Protected glossary terms that MUST be preserved verbatim without translation.
    pub protected_terms: Vec<String>,
}

/// Structured response returned by [`SingleShotChat::exec_tool_call`].
#[derive(Debug, Clone, Default)]
pub struct SingleShotResponse {
    /// Tool calls invoked by the model (expected to contain `submit_translations`).
    pub tool_calls: Vec<ToolCall>,
    /// Optional plain-text content returned by the model (used only for error diagnostics
    /// when the model fails to invoke `submit_translations`).
    pub text: Option<String>,
}

/// Validated outcome of a single-call background translation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickTranslateResult {
    /// Validated `(locale, raw_value)` pairs ready to persist to Automerge, SQLite and disk.
    pub translations: Vec<(String, String)>,
    /// Target locales skipped due to syntax validation errors (`(locale, error_message)`).
    pub skipped: Vec<(String, String)>,
    /// Requested target locales that the model omitted from `submit_translations`.
    pub missing: Vec<String>,
    /// Target locales where the model explicitly marked the natural translation as identical
    /// to the source text (e.g. true cognates such as `"Services"` in French).
    pub identical_locales: Vec<String>,
}

/// Abstraction over `genai::Client::exec_chat` enabling deterministic unit and headless tests.
pub trait SingleShotChat: Send + Sync {
    /// Executes a single non-streaming chat completion and returns tool calls and any text.
    fn exec_tool_call<'a>(
        &'a self,
        model_spec: &'a str,
        chat_req: ChatRequest,
        options: &'a ChatOptions,
    ) -> Pin<Box<dyn Future<Output = Result<SingleShotResponse>> + Send + 'a>>;
}

impl SingleShotChat for Client {
    fn exec_tool_call<'a>(
        &'a self,
        model_spec: &'a str,
        chat_req: ChatRequest,
        options: &'a ChatOptions,
    ) -> Pin<Box<dyn Future<Output = Result<SingleShotResponse>> + Send + 'a>> {
        Box::pin(async move {
            let response = self
                .exec_chat(model_spec, chat_req, Some(options))
                .await
                .context("AI translation request failed")?;
            let tool_calls: Vec<ToolCall> = response.tool_calls().into_iter().cloned().collect();
            let text = response.into_first_text();
            Ok(SingleShotResponse { tool_calls, text })
        })
    }
}

/// Splits a `"provider::model"` spec into a human-friendly `(provider_label, model_name)` pair.
pub fn split_provider_and_model(model_spec: &str) -> (String, String) {
    let provider = provider_label_from_spec(model_spec).unwrap_or_else(|| "AI".to_string());
    let model = model_spec
        .split_once("::")
        .map(|(_, m)| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| model_spec.trim().to_string());
    (provider, model)
}

/// Builds the single dedicated `submit_translations` tool definition for `target_locales`.
pub fn submit_translations_tool(target_locales: &[String]) -> Tool {
    let mut properties = serde_json::Map::new();
    for loc in target_locales {
        let label = format_locale_label(loc);
        properties.insert(
            loc.clone(),
            json!({
                "type": "string",
                "description": format!("Translated value-only message for {label}.")
            }),
        );
    }

    Tool::new(SUBMIT_TRANSLATIONS_TOOL_NAME)
        .with_description(
            "Submit the translated value-only message strings for every requested target locale.",
        )
        .with_schema(json!({
            "type": "object",
            "properties": {
                "translations": {
                    "type": "object",
                    "description": "Map of each requested BCP 47 target locale tag to its translated value-only string (do not include the message key or `=`).",
                    "properties": properties,
                    "required": target_locales,
                    "additionalProperties": { "type": "string" }
                },
                "identical_locales": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional list of target locale tags where the natural, idiomatic translation in that language is intentionally identical to the source text (e.g. true cognates like 'Services' in French)."
                }
            },
            "required": ["translations"],
            "additionalProperties": false
        }))
}

fn build_quick_translate_prompts(req: &QuickTranslateRequest) -> (String, String) {
    let (format_name, placeholder_hint) = match req.source_format {
        SourceFormat::IcuV2 => (
            "ICU MessageFormat 2 (.mf2)",
            "Preserve all MF2 syntax verbatim: placeholders like {$name}, functions like :number/:datetime, .input/.local/.match directives, selector keys and markup tags.",
        ),
        SourceFormat::Fluent => (
            "Project Fluent (.ftl)",
            "Preserve all Fluent syntax verbatim: placeables like { $name }, terms like { -brand }, function calls, selectors and variant keys.",
        ),
    };

    let protected_rule = if req.protected_terms.is_empty() {
        ""
    } else {
        " Protected terms MUST NEVER be translated, altered, pluralized or re-cased — copy them verbatim."
    };

    let system = format!(
        "Translate one {format_name} UI message into each requested target language and submit the result by calling the `{SUBMIT_TRANSLATIONS_TOOL_NAME}` tool. \
Translate naturally into each target language. If a target language's natural translation is genuinely identical to the source text (a true cognate like 'Services' in French), still include it in `translations` and also list that locale in `identical_locales`. \
{placeholder_hint}{protected_rule} \
Provide value-only strings (do not include the message key or `=`)."
    );

    let source_label = format_locale_label(&req.source_locale);
    let targets_label = req
        .target_locales
        .iter()
        .map(|loc| format_locale_label(loc))
        .collect::<Vec<_>>()
        .join(", ");

    let mut user = format!(
        "Key: {}\nSource ({source_label}): {}\nTargets: {targets_label}",
        req.key, req.source_value
    );
    if !req.protected_terms.is_empty() {
        user.push_str("\nProtected terms: ");
        user.push_str(&req.protected_terms.join(", "));
    }
    (system, user)
}

/// Builds the compact system + user [`ChatRequest`] with only the `submit_translations` tool.
pub fn build_quick_translate_request(req: &QuickTranslateRequest) -> ChatRequest {
    let (system, user) = build_quick_translate_prompts(req);
    ChatRequest::new(vec![ChatMessage::user(user)])
        .with_system(system)
        .with_tools(vec![submit_translations_tool(&req.target_locales)])
}

/// Parses and validates a [`SingleShotResponse`] expecting a `submit_translations` tool call.
pub fn parse_quick_translate_tool_response(
    req: &QuickTranslateRequest,
    response: &SingleShotResponse,
) -> Result<QuickTranslateResult, String> {
    let Some(call) = response
        .tool_calls
        .iter()
        .find(|tc| tc.fn_name == SUBMIT_TRANSLATIONS_TOOL_NAME)
        .or_else(|| response.tool_calls.first())
    else {
        let preview = response
            .text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_diagnostic(s, 140));
        return Err(match preview {
            Some(snippet) => format!(
                "Model did not call `{SUBMIT_TRANSLATIONS_TOOL_NAME}` (replied with text: \"{snippet}\")"
            ),
            None => format!(
                "Model returned an empty response without calling `{SUBMIT_TRANSLATIONS_TOOL_NAME}`"
            ),
        });
    };

    let obj = call
        .fn_arguments
        .get("translations")
        .and_then(serde_json::Value::as_object)
        .or_else(|| call.fn_arguments.as_object())
        .ok_or_else(|| {
            format!(
                "Tool call `{}` arguments did not contain a `translations` object",
                call.fn_name
            )
        })?;

    let lower_map: BTreeMap<String, String> = obj
        .iter()
        .filter_map(|(k, v)| {
            v.as_str()
                .map(|s| (k.trim().to_ascii_lowercase(), s.to_string()))
        })
        .collect();

    let identical_set: std::collections::HashSet<String> = call
        .fn_arguments
        .get("identical_locales")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let mut translations = Vec::new();
    let mut skipped = Vec::new();
    let mut missing = Vec::new();
    let mut identical_locales = Vec::new();

    for target_locale in &req.target_locales {
        if identical_set.contains(&target_locale.to_ascii_lowercase()) {
            identical_locales.push(target_locale.clone());
        }
        let Some(raw_val) = lower_map.get(&target_locale.to_ascii_lowercase()) else {
            missing.push(target_locale.clone());
            continue;
        };
        let cleaned = strip_accidental_key_prefix(&req.key, raw_val);
        if cleaned.is_empty() {
            skipped.push((
                target_locale.clone(),
                "Model returned an empty translation".to_string(),
            ));
            continue;
        }
        let check = check_single_message_for_preview(
            req.source_format,
            &req.source_locale,
            target_locale,
            &req.key,
            &cleaned,
            None,
            None,
            &[],
        );
        if check.has_error() {
            let err_msg = check
                .diagnostic
                .map(|d| d.message)
                .unwrap_or_else(|| "Invalid syntax".to_string());
            skipped.push((target_locale.clone(), err_msg));
        } else {
            translations.push((target_locale.clone(), cleaned));
        }
    }

    if translations.is_empty() && !req.target_locales.is_empty() {
        if let Some((loc, err)) = skipped.first() {
            return Err(format!("Invalid translation for {loc}: {err}"));
        }
        if !missing.is_empty() {
            return Err(format!(
                "Model omitted requested target locale(s): {}",
                missing.join(", ")
            ));
        }
        return Err("Model response did not contain any requested target locales".to_string());
    }

    Ok(QuickTranslateResult {
        translations,
        skipped,
        missing,
        identical_locales,
    })
}

/// Runs a single-call background translation using a real `genai::Client`.
pub async fn quick_translate_message(
    client: &Client,
    model_spec: &str,
    req: &QuickTranslateRequest,
) -> Result<QuickTranslateResult, String> {
    quick_translate_message_with(client, model_spec, req).await
}

/// Runs a single-call background translation using an injected [`SingleShotChat`] backend.
pub async fn quick_translate_message_with(
    chat: &dyn SingleShotChat,
    model_spec: &str,
    req: &QuickTranslateRequest,
) -> Result<QuickTranslateResult, String> {
    quick_translate_message_with_transcript(chat, model_spec, req, None).await
}

/// Runs a single-call background translation with optional persistent transcript logging.
pub async fn quick_translate_message_with_transcript(
    chat: &dyn SingleShotChat,
    model_spec: &str,
    req: &QuickTranslateRequest,
    transcript: Option<TranscriptContext>,
) -> Result<QuickTranslateResult, String> {
    if req.target_locales.is_empty() {
        return Ok(QuickTranslateResult {
            translations: Vec::new(),
            skipped: Vec::new(),
            missing: Vec::new(),
            identical_locales: Vec::new(),
        });
    }
    let (system_prompt, user_prompt) = build_quick_translate_prompts(req);
    log_and_record_quick_translate_request(
        transcript.as_ref(),
        model_spec,
        req,
        &system_prompt,
        &user_prompt,
    );
    let chat_req = ChatRequest::new(vec![ChatMessage::user(user_prompt)])
        .with_system(system_prompt)
        .with_tools(vec![submit_translations_tool(&req.target_locales)]);
    let options = build_chat_options(model_spec).with_temperature(0.1);
    let started = Instant::now();
    let response = match chat.exec_tool_call(model_spec, chat_req, &options).await {
        Ok(res) => res,
        Err(err) => {
            let err_str = err.to_string();
            warn!(
                model = %model_spec,
                key = %req.key,
                error = %err_str,
                "quick message translation request failed"
            );
            record_quick_translate_error(
                transcript.as_ref(),
                &req.key,
                Vec::new(),
                None,
                &err_str,
                started,
            );
            return Err(err_str);
        }
    };
    let parsed = parse_quick_translate_tool_response(req, &response);
    log_and_record_quick_translate_outcome(
        transcript.as_ref(),
        model_spec,
        &req.key,
        &response,
        &parsed,
        started,
    );
    parsed
}

fn log_and_record_quick_translate_request(
    transcript: Option<&TranscriptContext>,
    model_spec: &str,
    req: &QuickTranslateRequest,
    system_prompt: &str,
    user_prompt: &str,
) {
    info!(
        model = %model_spec,
        key = %req.key,
        source_locale = %req.source_locale,
        targets = ?req.target_locales,
        "starting quick message translation via submit_translations tool"
    );
    if let Some(tx_ctx) = transcript {
        let dedup_system = tx_ctx.take_system_prompt_if_new(system_prompt);
        tx_ctx.record(TranscriptEvent::QuickTranslateRequest {
            key: req.key.clone(),
            source_locale: req.source_locale.clone(),
            target_locales: req.target_locales.clone(),
            system_prompt: dedup_system,
            user_prompt: user_prompt.to_string(),
        });
    }
}

fn log_and_record_quick_translate_outcome(
    transcript: Option<&TranscriptContext>,
    model_spec: &str,
    key: &str,
    response: &SingleShotResponse,
    parsed: &Result<QuickTranslateResult, String>,
    started: Instant,
) {
    let logged_calls: Vec<TranscriptToolCall> = response
        .tool_calls
        .iter()
        .map(TranscriptToolCall::from)
        .collect();
    match parsed {
        Ok(res) => {
            info!(
                model = %model_spec,
                key = %key,
                translated = res.translations.len(),
                skipped = res.skipped.len(),
                missing = ?res.missing,
                "quick message translation parsed submit_translations tool call"
            );
            if let Some(tx_ctx) = transcript {
                tx_ctx.record(TranscriptEvent::QuickTranslateResponse {
                    key: key.to_string(),
                    status: "ok".to_string(),
                    tool_calls: logged_calls,
                    text: response.text.clone(),
                    parsed_translations: res.translations.clone(),
                    skipped: res
                        .skipped
                        .iter()
                        .map(|(loc, reason)| format!("{loc}: {reason}"))
                        .collect(),
                    missing: res.missing.clone(),
                    identical_locales: res.identical_locales.clone(),
                    error: None,
                    duration_ms: started.elapsed().as_millis() as u64,
                });
            }
        }
        Err(err) => {
            warn!(
                model = %model_spec,
                key = %key,
                tool_calls = response.tool_calls.len(),
                error = %err,
                "quick message translation failed to extract valid translations"
            );
            record_quick_translate_error(
                transcript,
                key,
                logged_calls,
                response.text.clone(),
                err,
                started,
            );
        }
    }
}

fn record_quick_translate_error(
    transcript: Option<&TranscriptContext>,
    key: &str,
    tool_calls: Vec<TranscriptToolCall>,
    text: Option<String>,
    err: &str,
    started: Instant,
) {
    if let Some(tx_ctx) = transcript {
        tx_ctx.record(TranscriptEvent::QuickTranslateResponse {
            key: key.to_string(),
            status: "error".to_string(),
            tool_calls,
            text,
            parsed_translations: Vec::new(),
            skipped: Vec::new(),
            missing: Vec::new(),
            identical_locales: Vec::new(),
            error: Some(err.to_string()),
            duration_ms: started.elapsed().as_millis() as u64,
        });
    }
}

fn format_locale_label(tag: &str) -> String {
    if let Some(info) = find_supported_locale(tag) {
        format!("{tag} ({})", info.english_name)
    } else {
        tag.to_string()
    }
}

fn truncate_diagnostic(text: &str, max_chars: usize) -> String {
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let clipped: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{clipped}…")
    } else {
        clipped
    }
}

fn strip_accidental_key_prefix(key: &str, value: &str) -> String {
    let trimmed = value.trim();
    if let Some(rest) = trimmed.strip_prefix(key) {
        let after_key = rest.trim_start();
        if let Some(after_eq) = after_key.strip_prefix('=') {
            return after_eq.trim_start().to_string();
        }
    }
    trimmed.to_string()
}
