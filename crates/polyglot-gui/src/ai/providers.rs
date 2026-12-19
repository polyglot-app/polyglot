//! Provider detection, model catalog discovery, and `provider::model` namespacing.

use crate::ai::keystore::{KeySource, KeyStore};
use futures::future::join_all;
use genai::Client;
use genai::adapter::AdapterKind;
use std::collections::HashSet;
use std::time::Duration;

/// Timeout used when probing a local Ollama daemon so startup never stalls.
const OLLAMA_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// Metadata for an AI provider supported by `genai`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderInfo {
    pub kind: AdapterKind,
    pub label: String,
    pub key_env: Option<&'static str>,
}

/// Models discovered for a single provider group in the UI picker.
#[derive(Debug, Clone)]
pub struct ProviderModels {
    pub provider: ProviderInfo,
    pub models: Vec<ModelChoice>,
    pub error: Option<String>,
}

/// Single selectable model inside a provider group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub provider_label: String,
    pub model: String,
    /// Full `genai` namespaced model specification (`"provider::model"`).
    pub spec: String,
}

/// Priority ordering so major providers appear first in Settings and the model picker.
fn provider_priority(kind: AdapterKind) -> (u8, &'static str) {
    let rank = match kind {
        AdapterKind::Anthropic => 0,
        AdapterKind::OpenAI => 1,
        AdapterKind::Gemini => 2,
        AdapterKind::OpenRouter => 3,
        AdapterKind::DeepSeek => 4,
        AdapterKind::Groq => 5,
        AdapterKind::Xai => 6,
        AdapterKind::Mistral => 7,
        AdapterKind::Cohere => 8,
        AdapterKind::Together => 9,
        AdapterKind::Fireworks => 10,
        AdapterKind::BedrockApi => 11,
        AdapterKind::Vertex => 12,
        AdapterKind::Ollama => 90,
        _ => 50,
    };
    (rank, kind.as_str())
}

/// Human-friendly display label for an [`AdapterKind`].
pub fn provider_display_label(kind: AdapterKind) -> String {
    match kind {
        AdapterKind::OpenAI | AdapterKind::OpenAIResp => "OpenAI".to_string(),
        AdapterKind::Gemini | AdapterKind::GeminiIx => "Google Gemini".to_string(),
        AdapterKind::Anthropic => "Anthropic".to_string(),
        AdapterKind::OpenRouter => "OpenRouter".to_string(),
        AdapterKind::DeepSeek => "DeepSeek".to_string(),
        AdapterKind::Groq => "Groq".to_string(),
        AdapterKind::Xai => "xAI".to_string(),
        AdapterKind::Mistral => "Mistral".to_string(),
        AdapterKind::Cohere => "Cohere".to_string(),
        AdapterKind::Together => "Together AI".to_string(),
        AdapterKind::Fireworks => "Fireworks AI".to_string(),
        AdapterKind::Ollama => "Ollama (Local)".to_string(),
        AdapterKind::OllamaCloud => "Ollama Cloud".to_string(),
        AdapterKind::BedrockApi => "AWS Bedrock".to_string(),
        AdapterKind::Vertex => "Google Vertex AI".to_string(),
        AdapterKind::GithubCopilot => "GitHub Models".to_string(),
        other => other.as_str().to_string(),
    }
}

/// Returns all API-key-authenticated providers supported by `genai`, deduplicated by their
/// environment variable name (e.g. `OpenAI`/`OpenAIResp` share `OPENAI_API_KEY`,
/// `Gemini`/`GeminiIx` share `GEMINI_API_KEY`).
pub fn all_configurable_providers() -> Vec<ProviderInfo> {
    let mut seen_envs = HashSet::new();
    let mut list = Vec::new();

    for &kind in AdapterKind::all() {
        let Some(env_name) = kind.default_key_env_name() else {
            continue;
        };
        if !seen_envs.insert(env_name) {
            continue;
        }
        list.push(ProviderInfo {
            kind,
            label: provider_display_label(kind),
            key_env: Some(env_name),
        });
    }

    list.sort_by_key(|p| provider_priority(p.kind));
    list
}

/// Returns providers that currently have a configured API key in either the OS keyring
/// or the environment (`env_fn`).
pub fn detect_available_providers(
    keystore: &KeyStore,
    env_fn: impl Fn(&str) -> Option<String>,
) -> Vec<ProviderInfo> {
    all_configurable_providers()
        .into_iter()
        .filter(|p| {
            p.key_env
                .is_some_and(|env_name| keystore.key_source(env_name, &env_fn) != KeySource::None)
        })
        .collect()
}

/// Reads a non-empty environment variable from `std::env::var`.
pub fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// Builds a `genai` namespaced `provider::model` string for a model listed under `group`.
///
/// If `genai`'s own adapter inference selects a sibling adapter sharing the same API-key
/// environment variable (for example `gpt-5` -> `openai_resp::gpt-5`, or `gemini-4` ->
/// `gemini_ix::gemini-4`), that sibling namespace is used so `genai` speaks the right protocol.
pub fn model_spec(group: AdapterKind, model: &str) -> String {
    let trimmed = model.trim();
    let effective_kind = if let Ok(inferred) = AdapterKind::from_model(trimmed)
        && inferred.default_key_env_name().is_some()
        && inferred.default_key_env_name() == group.default_key_env_name()
    {
        inferred
    } else {
        group
    };
    format!("{}::{trimmed}", effective_kind.as_lower_str())
}

/// Extracts a human-friendly provider label from a namespaced `"provider::model"` spec.
pub fn provider_label_from_spec(spec: &str) -> Option<String> {
    let (ns, _) = spec.split_once("::")?;
    let kind = AdapterKind::from_lower_str(ns)?;
    Some(provider_display_label(kind))
}

/// Queries available models concurrently for all configured providers plus an opportunistic
/// local Ollama probe.
pub async fn load_model_catalog(
    client: &Client,
    providers: &[ProviderInfo],
) -> Vec<ProviderModels> {
    let provider_futures = providers.iter().cloned().map(|provider| async move {
        match client.all_model_names(provider.kind, ()).await {
            Ok(mut names) => {
                names.retain(|n| !n.trim().is_empty());
                let models = names
                    .into_iter()
                    .map(|model| ModelChoice {
                        provider_label: provider.label.clone(),
                        spec: model_spec(provider.kind, &model),
                        model,
                    })
                    .collect();
                ProviderModels {
                    provider,
                    models,
                    error: None,
                }
            }
            Err(err) => ProviderModels {
                provider,
                models: Vec::new(),
                error: Some(err.to_string()),
            },
        }
    });

    let mut groups = join_all(provider_futures).await;

    // Opportunistically probe a local Ollama daemon without blocking if it isn't running.
    if let Ok(Ok(names)) = tokio::time::timeout(
        OLLAMA_PROBE_TIMEOUT,
        client.all_model_names(AdapterKind::Ollama, ()),
    )
    .await
    {
        let ollama_models: Vec<ModelChoice> = names
            .into_iter()
            .filter(|n| !n.trim().is_empty())
            .map(|model| ModelChoice {
                provider_label: provider_display_label(AdapterKind::Ollama),
                spec: model_spec(AdapterKind::Ollama, &model),
                model,
            })
            .collect();
        if !ollama_models.is_empty() {
            groups.push(ProviderModels {
                provider: ProviderInfo {
                    kind: AdapterKind::Ollama,
                    label: provider_display_label(AdapterKind::Ollama),
                    key_env: None,
                },
                models: ollama_models,
                error: None,
            });
        }
    }

    groups
}
