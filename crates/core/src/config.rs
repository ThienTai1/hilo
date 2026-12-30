//! Configuration loading, validation, and the root [`Config`] document.
//!
//! Focused pieces live in submodules and are re-exported here so callers keep
//! using `crate::config::*`.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::error::{HiloError, Result};

mod defaults;
mod desktop;
mod editable;
mod endpoint;
mod keybindings;
mod mcp;
mod permissions;
mod runtime;
mod settings;
mod theme;
mod trace;
mod web_v2;

pub use desktop::DesktopConfig;
pub use editable::EditableSettings;
pub use endpoint::{EndpointConfig, ProviderKind, TokenPricing};
pub use keybindings::{KeyBindingsConfig, KeyChord};
pub use mcp::McpConfig;
pub use permissions::PermissionConfig;
pub use runtime::{RuntimeConfig, ShellSandboxMode, ToolMode};
pub use settings::{SettingsConfig, StorageConfig};
pub use theme::{CustomTheme, Theme, ThemeColorKey, ThemeColorValue, parse_theme_color};
pub use trace::TraceConfig;
pub use web_v2::WebV2Config;

use defaults::{default_max_tokens, default_timeout_secs};
use endpoint::{normalize_endpoint_base_url, validate_base_url};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod theme_tests;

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
    #[serde(default)]
    pub settings: SettingsConfig,
    #[serde(default)]
    pub mcp: McpConfig,
    #[serde(default)]
    pub web_v2: WebV2Config,
    #[serde(default)]
    pub desktop: DesktopConfig,
    #[serde(default)]
    pub trace: TraceConfig,
}

impl Config {
    /// Load configuration, applying environment overrides and sensible defaults.
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let mut config = match explicit {
            Some(path) if path.exists() => Self::from_file(path)?,
            Some(_) => Self::default(),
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

    /// Persist the configuration as TOML, creating parent directories and
    /// replacing the file atomically.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, raw)?;
        fs::rename(&tmp, path)?;
        Ok(())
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
                        thinking_effort: None,
                        context_window: None,
                        input_cost_per_million: None,
                        output_cost_per_million: None,
                    });
                }
            }
        }

        if self.default_endpoint.is_none() {
            self.default_endpoint = env::var("HILO_DEFAULT_ENDPOINT").ok();
        }

        if let Ok(enabled) = env::var("HILO_WEB_V2_ENABLED") {
            self.web_v2.enabled = matches!(
                enabled.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Ok(path) = env::var("HILO_WEB_V2_CHROME_PATH")
            && !path.trim().is_empty()
        {
            self.web_v2.chrome_path = Some(path);
        }
        if let Ok(engine) = env::var("HILO_WEB_V2_ENGINE")
            && !engine.trim().is_empty()
        {
            self.web_v2.search_engine = engine;
        }
        if let Ok(headless) = env::var("HILO_WEB_V2_HEADLESS") {
            self.web_v2.headless = matches!(
                headless.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Some(timeout) = env::var("HILO_WEB_V2_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            self.web_v2.timeout_secs = timeout;
        }
        if let Ok(enabled) = env::var("HILO_DESKTOP_ENABLED") {
            self.desktop.enabled = matches!(
                enabled.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Some(budget) = env::var("HILO_COMPACTION_MAX_TOKENS")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
        {
            self.runtime.compaction_max_tokens = budget;
        }
        if let Some(delay) = env::var("HILO_PROVIDER_RETRY_DELAY_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            self.runtime.provider_retry_delay_ms = delay;
        }
        if let Ok(mode) = env::var("HILO_SHELL_SANDBOX")
            && let Some(mode) = ShellSandboxMode::parse(&mode)
        {
            self.runtime.shell_sandbox = mode;
        }
        if let Ok(enabled) = env::var("HILO_TRACE") {
            self.trace.enabled = matches!(
                enabled.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Ok(path) = env::var("HILO_TRACE_FILE")
            && !path.trim().is_empty()
        {
            self.trace.path = Some(PathBuf::from(path));
        }
        if let Some(chars) = env::var("HILO_TRACE_PREVIEW_CHARS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
        {
            self.trace.preview_chars = chars;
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
                thinking_effort: None,
                context_window: None,
                input_cost_per_million: None,
                output_cost_per_million: None,
            });
        }

        for endpoint in &mut self.endpoints {
            endpoint.base_url = normalize_endpoint_base_url(endpoint.provider, &endpoint.base_url);
        }

        if self.default_endpoint.is_none() {
            self.default_endpoint = self.endpoints.first().map(|e| e.name.clone());
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.settings.custom_theme.validate()?;
        self.settings.keybindings.validate()?;
        hilo_mcp::validate_servers(&self.mcp.servers)
            .map_err(|error| HiloError::Config(error.to_string()))?;
        if self.endpoints.is_empty() {
            return Err(HiloError::Config(
                "at least one endpoint must be configured".to_string(),
            ));
        }

        let mut names = std::collections::HashSet::new();
        for endpoint in &self.endpoints {
            if endpoint.name.trim().is_empty() {
                return Err(HiloError::Config(
                    "endpoint names must not be empty".to_string(),
                ));
            }
            if !names.insert(endpoint.name.as_str()) {
                return Err(HiloError::Config(format!(
                    "duplicate endpoint name '{}'",
                    endpoint.name
                )));
            }
            if endpoint.base_url.trim().is_empty() {
                return Err(HiloError::Config(format!(
                    "endpoint '{}' has an empty base_url",
                    endpoint.name
                )));
            }
            validate_base_url(&endpoint.name, &endpoint.base_url)?;
            endpoint.thinking_effort()?;
            if endpoint.model.trim().is_empty() {
                return Err(HiloError::Config(format!(
                    "endpoint '{}' has an empty model",
                    endpoint.name
                )));
            }
            for (field, value) in [
                ("input_cost_per_million", endpoint.input_cost_per_million),
                ("output_cost_per_million", endpoint.output_cost_per_million),
            ] {
                if let Some(price) = value
                    && (!price.is_finite() || price < 0.0)
                {
                    return Err(HiloError::Config(format!(
                        "endpoint '{}' has an invalid {field} price",
                        endpoint.name
                    )));
                }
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

    /// Add a new Ollama endpoint with a normalized URL/IP and validate the config.
    pub fn add_ollama_endpoint(
        &mut self,
        name: &str,
        base_url: &str,
        model: Option<&str>,
    ) -> Result<&EndpointConfig> {
        let name = name.trim();
        if name.is_empty() {
            return Err(HiloError::Config(
                "endpoint name cannot be empty".to_string(),
            ));
        }
        if self.endpoints.iter().any(|e| e.name == name) {
            return Err(HiloError::Config(format!(
                "endpoint '{name}' already exists"
            )));
        }
        let normalized_url = normalize_endpoint_base_url(ProviderKind::Ollama, base_url);
        let default_model = model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                self.endpoints
                    .iter()
                    .find(|e| e.provider == ProviderKind::Ollama && !e.model.is_empty())
                    .map(|e| e.model.clone())
                    .unwrap_or_else(|| "qwen2.5-coder:7b".to_string())
            });
        self.endpoints.push(EndpointConfig {
            name: name.to_string(),
            provider: ProviderKind::Ollama,
            base_url: normalized_url,
            model: default_model,
            api_key_env: None,
            timeout_secs: default_timeout_secs(),
            max_tokens: default_max_tokens(),
            thinking: false,
            thinking_effort: None,
            context_window: None,
            input_cost_per_million: None,
            output_cost_per_million: None,
        });
        self.validate()?;
        Ok(self.endpoints.last().expect("just pushed endpoint"))
    }

    /// Remove a configured endpoint by name. Keeps at least one endpoint.
    pub fn remove_endpoint(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        if self.endpoints.len() <= 1 {
            return Err(HiloError::Config(
                "cannot remove the only configured endpoint".to_string(),
            ));
        }
        let Some(pos) = self.endpoints.iter().position(|e| e.name == name) else {
            return Err(HiloError::Config(format!("unknown endpoint '{name}'")));
        };
        self.endpoints.remove(pos);
        if self.default_endpoint.as_deref() == Some(name) {
            self.default_endpoint = self.endpoints.first().map(|e| e.name.clone());
        }
        self.validate()?;
        Ok(())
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

    /// Trace file path: explicit configuration or `<data_dir>/traces/trace.jsonl`.
    pub fn trace_path(&self) -> PathBuf {
        crate::trace::resolve_path(
            self.trace
                .path
                .clone()
                .unwrap_or_else(|| self.data_dir().join("traces").join("trace.jsonl")),
        )
    }
}
