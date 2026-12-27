//! Endpoint, model, tool-mode, and editable settings management.

use std::{path::PathBuf, time::Duration};

use crate::config::EditableSettings;
use crate::error::{HiloError, Result};
use crate::provider::{build_provider_with_auth, build_registry_with_auth};
use crate::session::Session;

use super::App;
use super::EndpointSummary;

impl App {
    /// Current configuration values for one endpoint.
    pub fn settings(&self, endpoint: &str) -> EditableSettings {
        EditableSettings::from_config(&self.config(), endpoint)
    }

    /// All configured endpoints, in config order.
    pub fn endpoints(&self) -> Vec<EndpointSummary> {
        self.config()
            .endpoints
            .iter()
            .map(EndpointSummary::from_endpoint)
            .collect()
    }

    /// Fetch the model list available to an endpoint's configured provider and
    /// credential.
    pub async fn list_models(&self, endpoint_name: &str) -> Result<Vec<String>> {
        let provider = self.provider(endpoint_name)?;
        provider.list_models().await
    }

    /// Backwards-compatible name used by older callers; works for every
    /// endpoint provider now.
    /// Resolve the maximum context window for an endpoint/model. An explicit
    /// `context_window` config wins; otherwise providers that expose model
    /// metadata (currently Ollama) report the model's native limit.
    pub async fn context_window(&self, endpoint_name: &str, model: &str) -> Option<usize> {
        let config = self.config();
        let endpoint = config.endpoint(endpoint_name)?;
        if let Some(window) = endpoint.context_window.filter(|window| *window > 0) {
            return Some(window);
        }
        let mut endpoint = endpoint.clone();
        endpoint.model = model.to_string();
        let provider = build_provider_with_auth(&endpoint, self.auth.clone()).ok()?;
        provider.context_window().await.ok().flatten()
    }

    pub async fn installed_ollama_models(&self, endpoint_name: &str) -> Result<Vec<String>> {
        self.list_models(endpoint_name).await
    }

    /// Select a model for this session without changing config.
    pub fn select_model(&self, session: &mut Session, model: &str) -> Result<()> {
        let config = self.config();
        if config.endpoint(&session.meta.endpoint).is_none() {
            return Err(HiloError::Config(format!(
                "unknown endpoint '{}'",
                session.meta.endpoint
            )));
        }
        session.meta.model = model.to_owned();
        self.store.save_meta(&mut session.meta)?;
        self.remember_selection(&session.meta.endpoint, &session.meta.model);
        Ok(())
    }

    /// Backwards-compatible alias for [`App::select_model`].
    pub fn select_ollama_model(&self, session: &mut Session, model: &str) -> Result<()> {
        self.select_model(session, model)
    }

    pub fn endpoint(&self, name: &str) -> Option<EndpointSummary> {
        self.config()
            .endpoint(name)
            .map(EndpointSummary::from_endpoint)
    }

    /// Approval timeout for new turns. Settings changes apply to future turns.
    pub fn approval_timeout(&self) -> Duration {
        Duration::from_secs(self.config().runtime.approval_timeout_secs)
    }

    /// Switch how tools are advertised for this process. Configuration files are
    /// left untouched; this is the `--code-mode` switch.
    pub fn set_tool_mode(&self, mode: crate::config::ToolMode) {
        self.config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .runtime
            .tool_mode = mode;
    }

    /// Switch the active endpoint/model for this session only. The endpoint
    /// must already be configured; provider selection stays in the agent core.
    pub fn switch_endpoint(&self, session: &mut Session, name: &str) -> Result<EndpointSummary> {
        let endpoint = self.config().endpoint(name).cloned().ok_or_else(|| {
            HiloError::Config(format!(
                "unknown endpoint '{name}'; configured endpoints: {}",
                self.endpoints()
                    .iter()
                    .map(|endpoint| endpoint.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;

        session.meta.endpoint = endpoint.name.clone();
        session.meta.model = endpoint.model.clone();
        self.store.save_meta(&mut session.meta)?;
        self.remember_selection(&session.meta.endpoint, &session.meta.model);
        Ok(EndpointSummary::from_endpoint(&endpoint))
    }

    /// Validate, persist, and apply an edited settings snapshot. Returns the
    /// file written so the client can report it.
    pub fn save_settings(&self, endpoint: &str, settings: &EditableSettings) -> Result<PathBuf> {
        let mut config = self.config();
        settings.apply(&mut config, endpoint)?;
        let registry = build_registry_with_auth(&config, self.auth.clone())?;
        config.save(&self.config_path)?;

        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
        *self
            .registry
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = registry;
        Ok(self.config_path.clone())
    }

    /// Add a new Ollama server endpoint, persist config, and rebuild providers.
    pub fn add_ollama_endpoint(
        &self,
        name: &str,
        base_url: &str,
        model: Option<&str>,
    ) -> Result<EndpointSummary> {
        let mut config = self.config();
        let summary =
            EndpointSummary::from_endpoint(config.add_ollama_endpoint(name, base_url, model)?);
        let registry = build_registry_with_auth(&config, self.auth.clone())?;
        config.save(&self.config_path)?;

        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
        *self
            .registry
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = registry;
        Ok(summary)
    }

    /// Remove a configured endpoint, persist config, and rebuild providers.
    pub fn remove_endpoint(&self, name: &str) -> Result<()> {
        let mut config = self.config();
        config.remove_endpoint(name)?;
        let registry = build_registry_with_auth(&config, self.auth.clone())?;
        config.save(&self.config_path)?;

        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
        *self
            .registry
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = registry;
        Ok(())
    }
}
