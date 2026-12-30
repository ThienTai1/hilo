pub mod anthropic;
pub mod github_copilot;
pub mod google;
pub(crate) mod http;
pub mod ollama;
pub mod openai;
pub mod openai_codex;
pub mod openrouter;
pub mod registry;
pub(crate) mod retry;
pub mod types;

use std::sync::Arc;

use crate::auth::AuthManager;
use crate::config::{Config, EndpointConfig, ProviderKind};
use crate::error::Result;

pub use registry::ProviderRegistry;
pub use types::{
    ChatRequest, ChatResponse, Message, Provider, ProviderStream, Role, StreamEvent, TokenUsage,
    ToolCall, ToolDefinition,
};

/// Build the concrete provider for one endpoint.
pub fn build_provider(endpoint: &EndpointConfig) -> Result<Arc<dyn Provider>> {
    build_provider_with_auth(endpoint, AuthManager::from_env())
}

/// Build the concrete provider for one endpoint using a shared auth manager.
pub fn build_provider_with_auth(
    endpoint: &EndpointConfig,
    auth: AuthManager,
) -> Result<Arc<dyn Provider>> {
    match endpoint.provider {
        ProviderKind::Ollama => Ok(Arc::new(ollama::OllamaProvider::new(endpoint)?)),
        ProviderKind::OpenAi => Ok(Arc::new(openai::OpenAiProvider::with_options_and_auth(
            endpoint,
            openai::CompatOptions {
                stream_usage: true,
                thinking_control: true,
                ..openai::CompatOptions::default()
            },
            auth,
        )?)),
        ProviderKind::OpenRouter => Ok(Arc::new(openrouter::OpenRouterProvider::with_auth(
            endpoint, auth,
        )?)),
        ProviderKind::Anthropic => Ok(Arc::new(anthropic::AnthropicProvider::with_auth(
            endpoint, auth,
        )?)),
        ProviderKind::OpenAiCodex => Ok(Arc::new(openai_codex::OpenAiCodexProvider::with_auth(
            endpoint, auth,
        )?)),
        ProviderKind::Google => Ok(Arc::new(google::GoogleProvider::with_auth(endpoint, auth)?)),
        ProviderKind::GitHubCopilot => {
            if uses_copilot_anthropic_api(&endpoint.model) {
                Ok(Arc::new(anthropic::AnthropicProvider::with_copilot_auth(
                    endpoint, auth,
                )?))
            } else {
                Ok(Arc::new(github_copilot::GitHubCopilotProvider::with_auth(
                    endpoint, auth,
                )?))
            }
        }
        // DeepSeek exposes an OpenAI-compatible API and its own credential slot.
        ProviderKind::DeepSeek => Ok(Arc::new(openai::OpenAiProvider::with_options_and_auth(
            endpoint,
            openai::CompatOptions {
                kind: "deepseek",
                stream_usage: true,
                thinking_control: false,
                deepseek_thinking: true,
                require_api_key: true,
                ..openai::CompatOptions::default()
            },
            auth,
        )?)),
    }
}

/// Copilot serves Claude models through its Anthropic-compatible Messages API.
fn uses_copilot_anthropic_api(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    model.starts_with("claude") || model.contains("/claude")
}

/// Build every configured endpoint into a registry.
pub fn build_registry(config: &Config) -> Result<ProviderRegistry> {
    build_registry_with_auth(config, AuthManager::from_env())
}

/// Build every configured endpoint into a registry using a shared auth manager.
pub fn build_registry_with_auth(config: &Config, auth: AuthManager) -> Result<ProviderRegistry> {
    let mut registry = ProviderRegistry::new();
    for endpoint in &config.endpoints {
        registry.register(
            endpoint.name.clone(),
            build_provider_with_auth(endpoint, auth.clone())?,
        );
    }
    Ok(registry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_copilot_claude_models_to_anthropic_adapter() {
        assert!(uses_copilot_anthropic_api("claude-sonnet-4"));
        assert!(uses_copilot_anthropic_api("Claude-Opus-4.1"));
        assert!(uses_copilot_anthropic_api("copilot/claude-3.7-sonnet"));
        assert!(!uses_copilot_anthropic_api("gpt-4.1"));
        assert!(!uses_copilot_anthropic_api("o3"));
    }
}
