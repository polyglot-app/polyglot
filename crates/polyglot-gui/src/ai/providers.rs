//! Provider detection, model catalog discovery, and `provider::model` namespacing.

use crate::ai::keystore::{KeySource, KeyStore};
use crate::settings::{LocalProviderConfig, LocalProviderKind};
use futures::future::join_all;
use genai::Client;
use genai::adapter::AdapterKind;
use genai::resolver::{AuthData, Endpoint};
use std::collections::HashSet;
use std::time::Duration;

/// Timeout used when probing a user-configured local inference server.
const LOCAL_PROBE_TIMEOUT: Duration = Duration::from_millis(2500);

/// Default featured cloud providers shown in Settings → AI Providers before "Show more".
pub const FEATURED_PROVIDERS: [AdapterKind; 9] = [
    AdapterKind::OpenRouter,
    AdapterKind::Mistral,
    AdapterKind::DeepSeek,
    AdapterKind::Zai,
    AdapterKind::BedrockApi,
    AdapterKind::Kimi,
    AdapterKind::Gemini,
    AdapterKind::OpenAI,
    AdapterKind::Anthropic,
];

/// Returns `true` when `kind` is one of the featured cloud providers shown by default.
pub fn is_featured_provider(kind: AdapterKind) -> bool {
    FEATURED_PROVIDERS.contains(&kind)
}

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

/// Priority ordering so featured providers appear first in the exact requested order.
fn provider_priority(kind: AdapterKind) -> (u8, &'static str) {
    if let Some(pos) = FEATURED_PROVIDERS.iter().position(|&k| k == kind) {
        return (pos as u8, kind.as_str());
    }
    let rank = match kind {
        AdapterKind::Groq => 20,
        AdapterKind::Xai => 21,
        AdapterKind::Cohere => 22,
        AdapterKind::Together => 23,
        AdapterKind::Fireworks => 24,
        AdapterKind::Vertex => 25,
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
        AdapterKind::Zai => "Zai".to_string(),
        AdapterKind::Kimi => "Kimi".to_string(),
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
    if let Some(local_kind) = LocalProviderKind::from_slug(ns) {
        return Some(format!("{} (Local)", local_kind.display_label()));
    }
    let kind = AdapterKind::from_lower_str(ns)?;
    Some(provider_display_label(kind))
}

/// Builds a `genai` namespaced model spec for a configured local provider.
pub fn local_model_spec(kind: LocalProviderKind, model: &str) -> String {
    format!("{}::{}", kind.slug(), model.trim())
}

/// Probes a single configured local inference server on demand and returns its available models.
pub async fn probe_local_provider(
    client: &Client,
    config: &LocalProviderConfig,
) -> Result<Vec<ModelChoice>, String> {
    let endpoint = Endpoint::from_owned(config.endpoint_url());
    let auth = AuthData::from_single("not-needed");
    let label = format!("{} (Local)", config.kind.display_label());
    let res = tokio::time::timeout(
        LOCAL_PROBE_TIMEOUT,
        client.all_model_names(config.kind.adapter_kind(), (endpoint, auth)),
    )
    .await;

    match res {
        Ok(Ok(names)) => Ok(names
            .into_iter()
            .filter(|n| !n.trim().is_empty())
            .map(|model| ModelChoice {
                provider_label: label.clone(),
                spec: local_model_spec(config.kind, &model),
                model,
            })
            .collect()),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err(format!(
            "timed out connecting to {}",
            config.display_address()
        )),
    }
}

/// Queries available models concurrently for all configured cloud providers.
pub async fn load_model_catalog(
    client: &Client,
    providers: &[ProviderInfo],
) -> Vec<ProviderModels> {
    load_model_catalog_with_local(client, providers, &[]).await
}

/// Queries available models concurrently for all configured cloud providers and explicitly
/// enabled local providers (never performs an opportunistic unconfigured Ollama probe).
pub async fn load_model_catalog_with_local(
    client: &Client,
    providers: &[ProviderInfo],
    local_providers: &[LocalProviderConfig],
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

    let local_futures = local_providers
        .iter()
        .filter(|cfg| cfg.enabled)
        .cloned()
        .map(|cfg| async move {
            let label = format!("{} (Local)", cfg.kind.display_label());
            let provider = ProviderInfo {
                kind: cfg.kind.adapter_kind(),
                label,
                key_env: None,
            };
            match probe_local_provider(client, &cfg).await {
                Ok(models) => ProviderModels {
                    provider,
                    models,
                    error: None,
                },
                Err(err) => ProviderModels {
                    provider,
                    models: Vec::new(),
                    error: Some(err),
                },
            }
        });

    let (mut groups, local_groups) =
        futures::future::join(join_all(provider_futures), join_all(local_futures)).await;
    groups.extend(local_groups);
    groups
}
