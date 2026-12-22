//! Fast single-call background AI translation for the Message editor.
//!
//! Translates a single modified source message into all configured target locales in one
//! non-streaming `genai::Client::exec_chat` call without touching the AI Assistant panel or chat
//! history, while strictly preserving syntax placeholders and protected glossary terms.

use crate::ai::agent::build_chat_options;
use crate::ai::providers::provider_label_from_spec;
use anyhow::{Context as _, Result};
use genai::Client;
use genai::chat::{ChatMessage, ChatOptions, ChatRequest};
use polyglot_lib::{SourceFormat, check_single_message_for_preview};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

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

/// Validated outcome of a single-call background translation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickTranslateResult {
    /// Validated `(locale, raw_value)` pairs ready to persist to Automerge, SQLite and disk.
    pub translations: Vec<(String, String)>,
    /// Target locales skipped due to syntax validation errors (`(locale, error_message)`).
    pub skipped: Vec<(String, String)>,
}

/// Abstraction over `genai::Client::exec_chat` enabling deterministic unit tests.
pub trait SingleShotChat: Send + Sync {
    /// Executes a single non-streaming chat completion and returns the response text.
    fn exec_text<'a>(
        &'a self,
        model_spec: &'a str,
        chat_req: ChatRequest,
        options: &'a ChatOptions,
    ) -> Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>>;
}

impl SingleShotChat for Client {
    fn exec_text<'a>(
        &'a self,
        model_spec: &'a str,
        chat_req: ChatRequest,
        options: &'a ChatOptions,
    ) -> Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>> {
        Box::pin(async move {
            let response = self
                .exec_chat(model_spec, chat_req, Some(options))
                .await
                .context("AI translation request failed")?;
            let text = response
                .into_first_text()
                .ok_or_else(|| anyhow::anyhow!("AI provider returned an empty response"))?;
            Ok(text)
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

/// Builds the compact system + user [`ChatRequest`] for single-call multi-locale translation.
pub fn build_quick_translate_request(req: &QuickTranslateRequest) -> ChatRequest {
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
        " Protected terms listed in `protected_terms` MUST NEVER be translated, altered, pluralized or re-cased — copy them verbatim."
    };

    let system = format!(
        "You are a fast, precise software localization translator for {format_name}. \
Translate the single source message value into every requested target locale. \
{placeholder_hint}{protected_rule} \
Return ONLY a single raw JSON object mapping each target locale tag to its translated value-only string \
(do NOT include the message key or `=`, do NOT wrap in markdown code fences, do NOT add explanations)."
    );

    let mut payload = serde_json::Map::new();
    payload.insert("key".to_string(), serde_json::json!(req.key));
    payload.insert(
        "source_locale".to_string(),
        serde_json::json!(req.source_locale),
    );
    payload.insert(
        "source_value".to_string(),
        serde_json::json!(req.source_value),
    );
    payload.insert(
        "target_locales".to_string(),
        serde_json::json!(req.target_locales),
    );
    if !req.protected_terms.is_empty() {
        payload.insert(
            "protected_terms".to_string(),
            serde_json::json!(req.protected_terms),
        );
    }

    let user = serde_json::Value::Object(payload).to_string();
    ChatRequest::new(vec![ChatMessage::user(user)]).with_system(system)
}

/// Parses and validates a raw LLM JSON response into target `(locale, raw_value)` translations.
pub fn parse_quick_translate_response(
    req: &QuickTranslateRequest,
    raw: &str,
) -> Result<QuickTranslateResult, String> {
    let json_slice = extract_json_object(raw)
        .ok_or_else(|| "Model response did not contain a valid JSON object".to_string())?;
    let parsed: serde_json::Value = serde_json::from_str(json_slice)
        .map_err(|err| format!("Failed to parse translation JSON: {err}"))?;
    let obj = parsed
        .as_object()
        .ok_or_else(|| "Translation response must be a JSON object".to_string())?;

    let lower_map: BTreeMap<String, String> = obj
        .iter()
        .filter_map(|(k, v)| {
            v.as_str()
                .map(|s| (k.trim().to_ascii_lowercase(), s.to_string()))
        })
        .collect();

    let mut translations = Vec::new();
    let mut skipped = Vec::new();

    for target_locale in &req.target_locales {
        let Some(raw_val) = lower_map.get(&target_locale.to_ascii_lowercase()) else {
            continue;
        };
        let cleaned = strip_accidental_key_prefix(&req.key, raw_val);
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
            return Err(format!("Invalid translation syntax for {loc}: {err}"));
        }
        return Err("Model response did not contain any requested target locales".to_string());
    }

    Ok(QuickTranslateResult {
        translations,
        skipped,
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
    if req.target_locales.is_empty() {
        return Ok(QuickTranslateResult {
            translations: Vec::new(),
            skipped: Vec::new(),
        });
    }
    let chat_req = build_quick_translate_request(req);
    let options = build_chat_options(model_spec).with_temperature(0.1);
    let raw = chat
        .exec_text(model_spec, chat_req, &options)
        .await
        .map_err(|err| err.to_string())?;
    parse_quick_translate_response(req, &raw)
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let unfenced = if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest.find('\n').map(|ix| &rest[ix + 1..]).unwrap_or(rest);
        after_lang
            .trim_end()
            .strip_suffix("```")
            .unwrap_or(after_lang)
            .trim()
    } else {
        trimmed
    };
    let start = unfenced.find('{')?;
    let end = unfenced.rfind('}')?;
    (end >= start).then_some(&unfenced[start..=end])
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
