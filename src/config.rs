use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::error::{HiloError, Result};

/// Provider/protocol compatibility mode for an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Ollama,
    OpenAi,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Ollama => "ollama",
            ProviderKind::OpenAi => "openai",
        }
    }
}

/// A single configured model endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointConfig {
    pub name: String,
    pub provider: ProviderKind,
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
    /// Optional context-window hint, used by future compaction work.
    #[serde(default)]
    pub context_window: Option<usize>,
}

impl EndpointConfig {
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

/// Limits that keep a single agent run from running away.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    #[serde(default = "default_max_tool_iterations")]
    pub max_tool_iterations: usize,
    #[serde(default = "default_max_turn_secs")]
    pub max_turn_secs: u64,
    #[serde(default = "default_tool_timeout_secs")]
    pub tool_timeout_secs: u64,
    #[serde(default = "default_max_tool_output_bytes")]
    pub max_tool_output_bytes: usize,
    /// Never send the whole repository; cap how much a single read can return.
    #[serde(default = "default_read_limit_lines")]
    pub read_limit_lines: usize,
}

/// Centralised, risk-based approval settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionConfig {
    #[serde(default = "default_true")]
    pub allow_repo_reads: bool,
    #[serde(default = "default_true")]
    pub allow_repo_writes: bool,
    #[serde(default)]
    pub allow_outside_repo: bool,
    #[serde(default)]
    pub auto_approve_shell: bool,
    #[serde(default)]
    pub auto_approve_destructive: bool,
}

/// Where local session data lives.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageConfig {
    /// Override the default `~/.local/share/hilo/sessions` location.
    #[serde(default)]
    pub sessions_dir: Option<PathBuf>,
}

/// Root configuration document.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub default_endpoint: Option<String>,
    #[serde(default)]
    pub endpoints: Vec<EndpointConfig>,
    #[serde(default)]
    pub runtime: RuntimeConfig,
    #[serde(default)]
    pub permissions: PermissionConfig,
    #[serde(default)]
    pub storage: StorageConfig,
}

impl Config {
    /// Load configuration, applying environment overrides and sensible defaults.
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let mut config = match explicit {
            Some(path) => Self::from_file(path)?,
            None => match Self::default_path() {
                Some(path) if path.exists() => Self::from_file(&path)?,
                _ => Self::default(),
            },
        };

        config.apply_env_overrides();
        config.ensure_defaults();
        config.validate()?;
        Ok(config)
    }

    pub fn from_file(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path).map_err(|e| {
            HiloError::Config(format!("cannot read config {}: {e}", path.display()))
        })?;
        let config: Config = toml::from_str(&raw)?;
        Ok(config)
    }

    fn apply_env_overrides(&mut self) {
        // A single Ollama endpoint is a convenient zero-config default.
        let ollama_base = env::var("OLLAMA_BASE_URL").ok();
        let ollama_model = env::var("OLLAMA_MODEL").ok();
        let ollama_timeout = env::var("OLLAMA_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok());
        let ollama_thinking = env::var("OLLAMA_THINK").ok().map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        });

        if ollama_base.is_some() || ollama_model.is_some() || ollama_thinking.is_some() {
            match self
                .endpoints
                .iter_mut()
                .find(|e| e.provider == ProviderKind::Ollama)
            {
                Some(endpoint) => {
                    if let Some(base) = ollama_base {
                        endpoint.base_url = base;
                    }
                    if let Some(model) = ollama_model {
                        endpoint.model = model;
                    }
                    if let Some(timeout) = ollama_timeout {
                        endpoint.timeout_secs = timeout;
                    }
                    if let Some(thinking) = ollama_thinking {
                        endpoint.thinking = thinking;
                    }
                }
                None => {
                    self.endpoints.push(EndpointConfig {
                        name: "ollama".to_string(),
                        provider: ProviderKind::Ollama,
                        base_url: ollama_base
                            .unwrap_or_else(|| "http://localhost:11434".to_string()),
                        model: ollama_model.unwrap_or_else(|| "qwen2.5".to_string()),
                        api_key_env: None,
                        timeout_secs: ollama_timeout.unwrap_or_else(default_timeout_secs),
                        max_tokens: default_max_tokens(),
                        thinking: ollama_thinking.unwrap_or(false),
                        context_window: None,
                    });
                }
            }
        }

        if self.default_endpoint.is_none() {
            self.default_endpoint = env::var("HILO_DEFAULT_ENDPOINT").ok();
        }
    }

    fn ensure_defaults(&mut self) {
        if self.endpoints.is_empty() {
            self.endpoints.push(EndpointConfig {
                name: "ollama".to_string(),
                provider: ProviderKind::Ollama,
                base_url: "http://localhost:11434".to_string(),
                model: "qwen2.5".to_string(),
                api_key_env: None,
                timeout_secs: default_timeout_secs(),
                max_tokens: default_max_tokens(),
                thinking: false,
                context_window: None,
            });
        }

        if self.default_endpoint.is_none() {
            self.default_endpoint = self.endpoints.first().map(|e| e.name.clone());
        }
    }

    fn validate(&self) -> Result<()> {
        if self.endpoints.is_empty() {
            return Err(HiloError::Config(
                "at least one endpoint must be configured".to_string(),
            ));
        }

        for endpoint in &self.endpoints {
            if endpoint.name.trim().is_empty() {
                return Err(HiloError::Config(
                    "endpoint names must not be empty".to_string(),
                ));
            }
            if endpoint.base_url.trim().is_empty() {
                return Err(HiloError::Config(format!(
                    "endpoint '{}' has an empty base_url",
                    endpoint.name
                )));
            }
            if endpoint.model.trim().is_empty() {
                return Err(HiloError::Config(format!(
                    "endpoint '{}' has an empty model",
                    endpoint.name
                )));
            }
        }

        let default = self.default_endpoint.as_deref().unwrap_or_default();
        if self.endpoint(default).is_none() {
            return Err(HiloError::Config(format!(
                "default endpoint '{default}' is not configured"
            )));
        }

        Ok(())
    }

    pub fn endpoint(&self, name: &str) -> Option<&EndpointConfig> {
        self.endpoints.iter().find(|e| e.name == name)
    }

    pub fn default_endpoint(&self) -> &EndpointConfig {
        let name = self
            .default_endpoint
            .as_deref()
            .expect("validated config always has a default endpoint");
        self.endpoint(name)
            .expect("validated config always resolves the default endpoint")
    }

    /// `~/.config/hilo/config.toml` on Linux/macOS (platform-aware via `dirs`).
    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("hilo").join("config.toml"))
    }

    /// `~/.local/share/hilo` by default, or the configured override.
    pub fn data_dir(&self) -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("hilo")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.storage
            .sessions_dir
            .clone()
            .unwrap_or_else(|| self.data_dir().join("sessions"))
    }
}

fn default_true() -> bool {
    true
}

fn default_timeout_secs() -> u64 {
    60
}

fn default_max_tokens() -> u32 {
    4096
}

fn default_max_tool_iterations() -> usize {
    20
}

fn default_max_turn_secs() -> u64 {
    300
}

fn default_tool_timeout_secs() -> u64 {
    60
}

fn default_max_tool_output_bytes() -> usize {
    100_000
}

fn default_read_limit_lines() -> usize {
    400
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_tool_iterations: default_max_tool_iterations(),
            max_turn_secs: default_max_turn_secs(),
            tool_timeout_secs: default_tool_timeout_secs(),
            max_tool_output_bytes: default_max_tool_output_bytes(),
            read_limit_lines: default_read_limit_lines(),
        }
    }
}

impl Default for PermissionConfig {
    fn default() -> Self {
        Self {
            allow_repo_reads: true,
            allow_repo_writes: true,
            allow_outside_repo: false,
            auto_approve_shell: false,
            auto_approve_destructive: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_endpoints_from_toml() {
        let raw = r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
thinking = true

[[endpoints]]
name = "cloud"
provider = "openai"
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
api_key_env = "OPENAI_API_KEY"
"#;
        let config: Config = toml::from_str(raw).unwrap();
        assert_eq!(config.endpoints.len(), 2);
        assert_eq!(
            config.endpoint("cloud").unwrap().provider,
            ProviderKind::OpenAi
        );
        assert_eq!(
            config.runtime.max_tool_iterations,
            default_max_tool_iterations()
        );
        assert!(config.endpoint("local").unwrap().thinking);
        assert!(!config.endpoint("cloud").unwrap().thinking);
    }

    #[test]
    fn empty_config_gets_an_ollama_default() {
        let mut config = Config::default();
        config.ensure_defaults();
        config.validate().unwrap();
        assert_eq!(config.default_endpoint().provider, ProviderKind::Ollama);
    }

    #[test]
    fn invalid_default_endpoint_is_rejected() {
        let config = Config {
            default_endpoint: Some("missing".to_string()),
            ..Config::default()
        };
        assert!(config.validate().is_err());
    }
}
