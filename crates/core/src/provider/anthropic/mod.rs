//! Adapter for Anthropic's Messages API (`/v1/messages`).
//!
//! Supports both API-key auth (`x-api-key`) and Claude Pro/Max OAuth
//! (Bearer token with the Claude Code beta header and leading identity system
//! prompt that Anthropic requires for OAuth tokens).

use std::time::Duration;

use crate::auth::AuthManager;
use crate::config::EndpointConfig;
use crate::error::Result;

use super::http;

const ANTHROPIC_VERSION: &str = "2023-06-01";
const CLAUDE_CODE_SYSTEM: &str = "You are Claude Code, Anthropic's official CLI for Claude.";
const CLAUDE_CODE_VERSION: &str = "2.1.322";
const CLAUDE_CODE_TOOLS: &[&str] = &[
    "Read",
    "Write",
    "Edit",
    "Bash",
    "Grep",
    "Glob",
    "AskUserQuestion",
    "EnterPlanMode",
    "ExitPlanMode",
    "KillShell",
    "NotebookEdit",
    "Skill",
    "Task",
    "TaskOutput",
    "TodoWrite",
    "WebFetch",
    "WebSearch",
];

pub struct AnthropicProvider {
    name: String,
    model: String,
    base_url: String,
    max_tokens: u32,
    timeout: Duration,
    thinking: bool,
    client: reqwest::Client,
    auth: AuthManager,
    api_key_env: Option<String>,
    /// GitHub Copilot fronts Anthropic models on its own base URL, with
    /// Bearer auth and Copilot editor headers instead of Claude Code OAuth.
    copilot: bool,
    extra_headers: Vec<(&'static str, String)>,
    default_base_url: Option<&'static str>,
}

impl AnthropicProvider {
    pub fn new(endpoint: &EndpointConfig) -> Result<Self> {
        Self::with_auth(endpoint, AuthManager::from_env())
    }

    pub(crate) fn with_auth(endpoint: &EndpointConfig, auth: AuthManager) -> Result<Self> {
        Self::build(endpoint, auth, false, Vec::new(), None)
    }

    pub(crate) fn with_copilot_auth(endpoint: &EndpointConfig, auth: AuthManager) -> Result<Self> {
        Self::build(
            endpoint,
            auth,
            true,
            super::github_copilot::copilot_headers(),
            Some(super::github_copilot::DEFAULT_BASE_URL),
        )
    }

    fn build(
        endpoint: &EndpointConfig,
        auth: AuthManager,
        copilot: bool,
        extra_headers: Vec<(&'static str, String)>,
        default_base_url: Option<&'static str>,
    ) -> Result<Self> {
        let timeout = endpoint.timeout();
        let client = http::client(timeout)?;
        Ok(Self {
            name: endpoint.name.clone(),
            model: endpoint.model.clone(),
            base_url: endpoint.base_url.trim_end_matches('/').to_string(),
            max_tokens: endpoint.max_tokens,
            timeout,
            thinking: endpoint.thinking,
            client,
            auth,
            api_key_env: endpoint.api_key_env.clone(),
            copilot,
            extra_headers,
            default_base_url,
        })
    }
}

mod client;
mod protocol;
mod provider;

#[cfg(test)]
mod tests;
