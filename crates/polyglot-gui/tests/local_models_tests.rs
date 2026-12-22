//! Tests for featured AI provider ordering, local model configuration and `genai` routing.

use genai::adapter::AdapterKind;
use polyglot_gui::ai::keystore::{
    KeyStore, LocalProviderRegistry, build_genai_client_with_local, parse_local_model_spec,
};
use polyglot_gui::ai::providers::{
    FEATURED_PROVIDERS, all_configurable_providers, is_featured_provider,
    load_model_catalog_with_local, local_model_spec, provider_display_label,
    provider_label_from_spec,
};
use polyglot_gui::settings::{GuiSettings, LocalProviderConfig, LocalProviderKind};
use std::sync::{Arc, RwLock};

#[test]
fn featured_providers_appear_first_in_exact_requested_order() {
    let expected = [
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
    assert_eq!(FEATURED_PROVIDERS, expected);

    let all = all_configurable_providers();
    assert!(all.len() > expected.len());
    let first_nine: Vec<AdapterKind> = all.iter().take(expected.len()).map(|p| p.kind).collect();
    assert_eq!(first_nine, expected);

    for kind in expected {
        assert!(is_featured_provider(kind));
    }
    assert!(!is_featured_provider(AdapterKind::Groq));
    assert!(!is_featured_provider(AdapterKind::Cohere));
    assert_eq!(provider_display_label(AdapterKind::Zai), "Zai");
    assert_eq!(provider_display_label(AdapterKind::Kimi), "Kimi");
}

#[test]
fn local_provider_config_endpoint_normalization_and_settings_round_trip() {
    let ollama = LocalProviderConfig::default_for(LocalProviderKind::Ollama);
    assert!(!ollama.enabled);
    assert_eq!(ollama.display_address(), "localhost:11434");
    assert_eq!(ollama.endpoint_url(), "http://localhost:11434/");

    let lan_lm_studio = LocalProviderConfig {
        kind: LocalProviderKind::LmStudio,
        enabled: true,
        host: "192.168.1.42".to_string(),
        port: 1235,
    };
    assert_eq!(lan_lm_studio.display_address(), "192.168.1.42:1235");
    assert_eq!(lan_lm_studio.endpoint_url(), "http://192.168.1.42:1235/v1/");

    let https_vllm = LocalProviderConfig {
        kind: LocalProviderKind::Vllm,
        enabled: true,
        host: "https://llm.homelab.lan".to_string(),
        port: 8443,
    };
    assert_eq!(https_vllm.display_address(), "https://llm.homelab.lan:8443");
    assert_eq!(
        https_vllm.endpoint_url(),
        "https://llm.homelab.lan:8443/v1/"
    );

    let ipv6_llama = LocalProviderConfig {
        kind: LocalProviderKind::LlamaCpp,
        enabled: true,
        host: "::1".to_string(),
        port: 8080,
    };
    assert_eq!(ipv6_llama.endpoint_url(), "http://[::1]:8080/v1/");

    let mut settings = GuiSettings::default();
    assert!(settings.enabled_local_providers().is_empty());
    assert_eq!(settings.all_local_provider_configs().len(), 4);

    settings.set_local_provider_config(lan_lm_studio.clone());
    assert_eq!(
        settings.enabled_local_providers(),
        vec![lan_lm_studio.clone()]
    );

    let path = std::env::temp_dir().join(format!(
        "polyglot-local-models-settings-{}.json",
        std::process::id()
    ));
    assert!(settings.save_to(&path).is_ok());
    let reloaded = GuiSettings::load_from(&path);
    let _ = std::fs::remove_file(&path);
    assert_eq!(
        reloaded.local_provider_config(LocalProviderKind::LmStudio),
        lan_lm_studio
    );
    assert!(
        !reloaded
            .local_provider_config(LocalProviderKind::Ollama)
            .enabled
    );
}

#[test]
fn local_model_spec_parsing_and_provider_labels() {
    assert_eq!(
        local_model_spec(LocalProviderKind::Ollama, "llama3.2"),
        "ollama::llama3.2"
    );
    assert_eq!(
        local_model_spec(LocalProviderKind::LmStudio, "qwen2.5"),
        "lm_studio::qwen2.5"
    );
    assert_eq!(
        parse_local_model_spec("lm_studio::gpt-oss-20b"),
        Some((LocalProviderKind::LmStudio, "gpt-oss-20b"))
    );
    assert_eq!(
        parse_local_model_spec("llama_cpp::mistral"),
        Some((LocalProviderKind::LlamaCpp, "mistral"))
    );
    assert_eq!(
        parse_local_model_spec("vllm::deepseek-r1"),
        Some((LocalProviderKind::Vllm, "deepseek-r1"))
    );
    assert_eq!(parse_local_model_spec("openai::gpt-4o"), None);
    assert_eq!(parse_local_model_spec("ollama::"), None);

    assert_eq!(
        provider_label_from_spec("ollama::llama3").as_deref(),
        Some("Ollama (Local)")
    );
    assert_eq!(
        provider_label_from_spec("lm_studio::qwen").as_deref(),
        Some("LM Studio (Local)")
    );
    assert_eq!(
        provider_label_from_spec("llama_cpp::mistral").as_deref(),
        Some("llama.cpp (Local)")
    );
    assert_eq!(
        provider_label_from_spec("vllm::deepseek").as_deref(),
        Some("vLLM (Local)")
    );
}

#[tokio::test]
async fn genai_service_target_resolver_routes_local_models_dynamically() {
    let keystore = KeyStore::init_in_memory();
    let registry: LocalProviderRegistry = Arc::new(RwLock::new(vec![
        LocalProviderConfig {
            kind: LocalProviderKind::Ollama,
            enabled: true,
            host: "192.168.1.50".to_string(),
            port: 11435,
        },
        LocalProviderConfig {
            kind: LocalProviderKind::LmStudio,
            enabled: true,
            host: "homelab.lan".to_string(),
            port: 1234,
        },
        LocalProviderConfig {
            kind: LocalProviderKind::Vllm,
            enabled: true,
            host: "https://vllm.home.arpa".to_string(),
            port: 8443,
        },
    ]));

    let client = match build_genai_client_with_local(keystore, registry.clone()) {
        Ok(c) => c,
        Err(err) => panic!("failed to build genai client: {err}"),
    };

    let ollama_target = match client.resolve_service_target("ollama::llama3.2").await {
        Ok(t) => t,
        Err(err) => panic!("ollama target resolution failed: {err}"),
    };
    assert_eq!(ollama_target.model.adapter_kind, AdapterKind::Ollama);
    assert_eq!(
        ollama_target.endpoint.base_url(),
        "http://192.168.1.50:11435/"
    );

    // OpenAI-like model name under lm_studio:: must route to LM Studio without requiring OPENAI_API_KEY
    let lm_target = match client
        .resolve_service_target("lm_studio::gpt-oss-20b")
        .await
    {
        Ok(t) => t,
        Err(err) => panic!("lm_studio target resolution failed: {err}"),
    };
    assert_eq!(lm_target.model.adapter_kind, AdapterKind::OpenAI);
    assert_eq!(&*lm_target.model.model_name, "gpt-oss-20b");
    assert_eq!(lm_target.endpoint.base_url(), "http://homelab.lan:1234/v1/");

    let vllm_target = match client.resolve_service_target("vllm::deepseek-r1").await {
        Ok(t) => t,
        Err(err) => panic!("vllm target resolution failed: {err}"),
    };
    assert_eq!(vllm_target.model.adapter_kind, AdapterKind::OpenAI);
    assert_eq!(&*vllm_target.model.model_name, "deepseek-r1");
    assert_eq!(
        vllm_target.endpoint.base_url(),
        "https://vllm.home.arpa:8443/v1/"
    );

    // Live registry update takes effect immediately without rebuilding Client
    if let Ok(mut guard) = registry.write() {
        guard.push(LocalProviderConfig {
            kind: LocalProviderKind::LlamaCpp,
            enabled: true,
            host: "10.0.0.9".to_string(),
            port: 9090,
        });
    }
    let llama_target = match client.resolve_service_target("llama_cpp::qwen2.5").await {
        Ok(t) => t,
        Err(err) => panic!("llama_cpp target resolution failed: {err}"),
    };
    assert_eq!(llama_target.model.adapter_kind, AdapterKind::OpenAI);
    assert_eq!(llama_target.endpoint.base_url(), "http://10.0.0.9:9090/v1/");
}

#[tokio::test]
async fn load_model_catalog_does_not_opportunistically_probe_disabled_local_providers() {
    let keystore = KeyStore::init_in_memory();
    let registry: LocalProviderRegistry = Arc::new(RwLock::new(Vec::new()));
    let client = match build_genai_client_with_local(keystore, registry) {
        Ok(c) => c,
        Err(err) => panic!("failed to build genai client: {err}"),
    };
    let disabled = vec![LocalProviderConfig::default_for(LocalProviderKind::Ollama)];
    let catalog = load_model_catalog_with_local(&client, &[], &disabled).await;
    assert!(catalog.is_empty());
}
