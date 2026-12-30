//! Model endpoint configuration, provider kinds, and pricing.

use std::{env, time::Duration};

use serde::{Deserialize, Serialize};

use crate::error::{HiloError, Result};

use super::defaults::{default_max_tokens, default_timeout_secs};

/// Provider/protocol compatibility mode for an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderKind {
    #[serde(rename = "ollama")]
    Ollama,
    #[serde(rename = "openai", alias = "openai-compatible")]
    OpenAi,
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "openai-codex", alias = "codex", alias = "chatgpt")]
    OpenAiCodex,
    #[serde(rename = "google", alias = "gemini")]
    Google,
    #[serde(rename = "github-copilot", alias = "copilot")]
    GitHubCopilot,
    #[serde(rename = "deepseek")]
    DeepSeek,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Ollama => "ollama",
            ProviderKind::OpenAi => "openai",
            ProviderKind::OpenRouter => "openrouter",
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::OpenAiCodex => "openai-codex",
            ProviderKind::Google => "google",
            ProviderKind::GitHubCopilot => "github-copilot",
            ProviderKind::DeepSeek => "deepseek",
        }
    }

    /// Base URL used when an endpoint omits `base_url`.
    pub fn default_base_url(self) -> &'static str {
        match self {
            ProviderKind::Ollama => "http://localhost:11434",
            ProviderKind::OpenAi => "https://api.openai.com/v1",
            ProviderKind::OpenRouter => "https://openrouter.ai/api/v1",
            ProviderKind::Anthropic => "https://api.anthropic.com",
            ProviderKind::OpenAiCodex => "https://chatgpt.com/backend-api",
            ProviderKind::Google => "https://generativelanguage.googleapis.com",
            ProviderKind::GitHubCopilot => "https://api.individual.githubcopilot.com",
            ProviderKind::DeepSeek => "https://api.deepseek.com/v1",
        }
    }

    /// Provider id used by `auth.json` and login/logout commands, if this
    /// endpoint needs credentials.
    pub fn auth_provider_id(self) -> Option<&'static str> {
        match self {
            ProviderKind::Ollama => None,
            ProviderKind::OpenAi => Some("openai"),
            ProviderKind::OpenRouter => Some("openrouter"),
            ProviderKind::Anthropic => Some("anthropic"),
            ProviderKind::OpenAiCodex => Some("openai-codex"),
            ProviderKind::Google => Some("google"),
            ProviderKind::GitHubCopilot => Some("github-copilot"),
            ProviderKind::DeepSeek => Some("deepseek"),
        }
    }
}

/// A single configured model endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointConfig {
    pub name: String,
    pub provider: ProviderKind,
    /// API root. May be omitted; each provider fills in its public default.
    #[serde(default)]
    pub base_url: String,
    pub model: String,
    /// Name of the environment variable holding the credential, if any.
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    /// Request and surface model reasoning where the provider supports it.
    /// For Ollama this sends `think: true`; reasoning-capable OpenAI-compatible
    /// servers stream `reasoning_content` on their own.
    #[serde(default)]
    pub thinking: bool,
    /// Reasoning effort for providers that expose a thinking level (DeepSeek:
    /// `low`, `high`, or `max`). `None` leaves the provider default in place.
    #[serde(default)]
    pub thinking_effort: Option<String>,
    /// Optional model context-window size for the TUI usage display.
    #[serde(default)]
    pub context_window: Option<usize>,
    /// Optional input price in USD per million tokens. When either price is
    /// set, it overrides the built-in estimate table for hosted providers.
    #[serde(default)]
    pub input_cost_per_million: Option<f64>,
    /// Optional output price in USD per million tokens.
    #[serde(default)]
    pub output_cost_per_million: Option<f64>,
}

/// Per-token pricing used to estimate spend for hosted providers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenPricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
}

impl TokenPricing {
    pub fn estimate(&self, input_tokens: u64, output_tokens: u64) -> f64 {
        input_tokens as f64 / 1_000_000.0 * self.input_per_million
            + output_tokens as f64 / 1_000_000.0 * self.output_per_million
    }
}

impl EndpointConfig {
    /// Validated thinking-effort value (`low`, `high`, or `max`), normalized to
    /// lowercase. Returns `None` when the endpoint leaves the provider default
    /// in place. Aliases accepted by DeepSeek (`minimal`, `medium`, `xhigh`,
    /// `ultra`) are normalized onto the three documented levels.
    pub fn thinking_effort(&self) -> Result<Option<&'static str>> {
        let Some(raw) = self.thinking_effort.as_deref().map(str::trim) else {
            return Ok(None);
        };
        if raw.is_empty() {
            return Ok(None);
        }
        let normalized = match raw.to_ascii_lowercase().as_str() {
            "minimal" | "low" => "low",
            "medium" | "high" => "high",
            "xhigh" | "max" | "ultra" => "max",
            _ => {
                return Err(HiloError::Config(format!(
                    "endpoint '{}' has an invalid thinking_effort '{raw}'; use low, high, or max",
                    self.name
                )));
            }
        };
        Ok(Some(normalized))
    }

    /// Resolve pricing for cost estimates. Explicit per-endpoint prices win;
    /// otherwise a small built-in table covers common hosted models. Local
    /// Ollama endpoints have no cost estimate.
    pub fn pricing(&self) -> Option<TokenPricing> {
        if self.input_cost_per_million.is_some() || self.output_cost_per_million.is_some() {
            let input = self.input_cost_per_million.unwrap_or(0.0);
            let output = self.output_cost_per_million.unwrap_or(0.0);
            if input.is_finite() && output.is_finite() && input >= 0.0 && output >= 0.0 {
                return Some(TokenPricing {
                    input_per_million: input,
                    output_per_million: output,
                });
            }
            return None;
        }
        if self.provider == ProviderKind::Ollama {
            return None;
        }
        default_model_pricing(&self.model)
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs)
    }

    /// Resolve the credential from the configured environment variable.
    pub fn api_key(&self) -> Option<String> {
        self.api_key_env
            .as_ref()
            .and_then(|name| env::var(name).ok())
            .filter(|value| !value.trim().is_empty())
    }
}

/// Approximate list prices (USD per million tokens) for common hosted models.
/// Values are estimates only and can always be overridden per endpoint.
fn default_model_pricing(model: &str) -> Option<TokenPricing> {
    let lower = model.trim().to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let table: &[(&str, f64, f64)] = &[
        ("gpt-4o-mini", 0.15, 0.60),
        ("gpt-4o", 2.50, 10.0),
        ("gpt-4.1-mini", 0.40, 1.60),
        ("gpt-4.1-nano", 0.10, 0.40),
        ("gpt-4.1", 2.00, 8.00),
        ("gpt-5-mini", 0.25, 2.00),
        ("gpt-5", 1.25, 10.0),
        ("o4-mini", 1.10, 4.40),
        ("o3-mini", 1.10, 4.40),
        ("o3", 2.00, 8.00),
        ("claude-opus", 15.0, 75.0),
        ("claude-sonnet", 3.0, 15.0),
        ("claude-haiku", 0.80, 4.0),
        ("gemini-2.5-pro", 1.25, 10.0),
        ("gemini-2.5-flash", 0.30, 2.50),
        ("gemini-2.0-flash", 0.10, 0.40),
        ("gemini-1.5-pro", 1.25, 5.0),
        ("gemini-1.5-flash", 0.075, 0.30),
    ];
    table
        .iter()
        .find(|(needle, _, _)| name.contains(needle))
        .map(|(_, input, output)| TokenPricing {
            input_per_million: *input,
            output_per_million: *output,
        })
}

/// Normalize a configured base URL. Empty values fall back to the provider
/// default. For Ollama, a bare `host`, `host:port`, IPv4 address, or IPv6
/// literal gets `http://` and the default Ollama port `11434` when no port is
/// present, so a remote device can be entered simply as `192.168.1.50`.
pub(super) fn normalize_endpoint_base_url(provider: ProviderKind, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return provider.default_base_url().to_string();
    }
    let candidate = if provider == ProviderKind::Ollama && !raw.contains("://") {
        let authority = if raw.starts_with('[') {
            if raw.contains("]:") {
                raw.to_string()
            } else {
                format!("{raw}:11434")
            }
        } else {
            match raw.matches(':').count() {
                0 => format!("{raw}:11434"),
                1 => raw.to_string(),
                // Unbracketed IPv6 literal.
                _ => format!("[{raw}]:11434"),
            }
        };
        format!("http://{authority}")
    } else {
        raw.to_string()
    };
    candidate.trim_end_matches('/').to_string()
}

/// Validate an endpoint's HTTP(S) root. Remote Ollama servers use the same
/// URL format as local ones: `http://host:port`, a hostname, or an IPv6
/// literal such as `http://[fd00::10]:11434`.
pub(super) fn validate_base_url(endpoint: &str, raw: &str) -> Result<()> {
    let url = reqwest::Url::parse(raw).map_err(|error| {
        HiloError::Config(format!(
            "endpoint '{endpoint}' has an invalid base_url '{raw}': {error}"
        ))
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(HiloError::Config(format!(
            "endpoint '{endpoint}' base_url must start with http:// or https://"
        )));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(HiloError::Config(format!(
            "endpoint '{endpoint}' base_url '{raw}' has no host"
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(HiloError::Config(format!(
            "endpoint '{endpoint}' base_url must not contain credentials"
        )));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(HiloError::Config(format!(
            "endpoint '{endpoint}' base_url must not contain a query or fragment"
        )));
    }
    Ok(())
}
