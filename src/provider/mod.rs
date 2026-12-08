pub mod ollama;
pub mod openai;
pub mod registry;
pub mod types;

use std::sync::Arc;

use crate::config::{Config, EndpointConfig, ProviderKind};
use crate::error::Result;

pub use registry::ProviderRegistry;
pub use types::{
    ChatRequest, ChatResponse, Message, Provider, ProviderStream, Role, StreamEvent, TokenUsage,
    ToolCall, ToolDefinition,
};

/// Build the concrete provider for one endpoint.
pub fn build_provider(endpoint: &EndpointConfig) -> Result<Arc<dyn Provider>> {
    match endpoint.provider {
        ProviderKind::Ollama => Ok(Arc::new(ollama::OllamaProvider::new(endpoint)?)),
        ProviderKind::OpenAi => Ok(Arc::new(openai::OpenAiProvider::new(endpoint)?)),
    }
}

/// Build every configured endpoint into a registry.
pub fn build_registry(config: &Config) -> Result<ProviderRegistry> {
    let mut registry = ProviderRegistry::new();
    for endpoint in &config.endpoints {
        registry.register(endpoint.name.clone(), build_provider(endpoint)?);
    }
    Ok(registry)
}
