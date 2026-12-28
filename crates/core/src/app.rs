//! Application/session runtime wiring configuration, providers, storage, and
//! the agent together. Focused concerns live in submodules and implement
//! methods on [`App`].

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

use crate::auth::AuthManager;
use crate::config::{Config, EndpointConfig};
use crate::error::{HiloError, Result};
use crate::permission::PermissionGrants;
use crate::provider::{ProviderRegistry, build_registry_with_auth};
use crate::resources::{self, ProjectResources};
use crate::session::SessionStore;

mod desktop;
mod mcp;
mod permissions;
mod preferences;
mod project;
mod sessions;
mod settings;
mod subagents;
mod turns;
mod web_v2;

use preferences::{load_app_state, remembered_endpoint, unknown_endpoint_error};

/// Presentation-neutral view of a configured endpoint.
#[derive(Debug, Clone, PartialEq)]
pub struct EndpointSummary {
    pub name: String,
    pub provider: String,
    pub model: String,
    pub thinking: bool,
    pub context_window: Option<usize>,
    pub pricing: Option<crate::config::TokenPricing>,
}

impl EndpointSummary {
    fn from_endpoint(endpoint: &EndpointConfig) -> Self {
        Self {
            name: endpoint.name.clone(),
            provider: endpoint.provider.as_str().to_string(),
            model: endpoint.model.clone(),
            thinking: endpoint.thinking,
            context_window: endpoint.context_window,
            pricing: endpoint.pricing(),
        }
    }
}

/// Application/session runtime: wires configuration, providers, storage, and
/// the agent together. The CLI is only one client of this type.
pub struct App {
    config: RwLock<Config>,
    pub project_dir: PathBuf,
    /// Project instructions and skills, reloadable from disk with `/reload`.
    resources: RwLock<ProjectResources>,
    pub store: SessionStore,
    registry: RwLock<ProviderRegistry>,
    pub endpoint_name: String,
    preferred_endpoint: RwLock<String>,
    preferred_model: RwLock<Option<String>>,
    /// File that settings writes go to. Explicit `--config` paths win;
    /// otherwise the platform default path is used.
    config_path: PathBuf,
    /// Last selected endpoint/model, kept alongside the active config file.
    state_path: PathBuf,
    /// Session-scoped "Always Allow" grants. Agent Core owns the policy; the
    /// TUI only ever reports the user's choice.
    pub permission_grants: Arc<Mutex<PermissionGrants>>,
    /// Background subagent task registry shared with presentation clients.
    subagent_tasks: Arc<crate::subagent::SubagentTaskManager>,
    auth: AuthManager,
    mcp: crate::mcp::McpHub,
}

impl App {
    pub fn bootstrap(
        project_dir: Option<PathBuf>,
        config_path: Option<PathBuf>,
        endpoint: Option<String>,
    ) -> Result<Self> {
        let project_dir = match project_dir {
            Some(dir) => dir,
            None => std::env::current_dir()?,
        };
        let project_dir = project_dir.canonicalize().map_err(|error| {
            HiloError::Config(format!(
                "cannot resolve project directory '{}': {error}",
                project_dir.display()
            ))
        })?;

        let resolved_config_path = config_path
            .clone()
            .or_else(Config::default_path)
            .unwrap_or_else(|| project_dir.join("hilo.toml"));
        let create_config = !resolved_config_path.exists();
        let config = Config::load(config_path.as_deref())?;
        if create_config {
            config.save(&resolved_config_path)?;
        }
        let state_path = resolved_config_path.with_extension("state.json");
        let saved_state = load_app_state(&state_path);

        let auth = AuthManager::from_env();
        let registry = build_registry_with_auth(&config, auth.clone())?;
        let mcp = crate::mcp::McpHub::new(config.mcp.servers.clone());
        let store = SessionStore::new(config.sessions_dir());
        let resources = resources::load(&project_dir);
        let permission_grants = Arc::new(Mutex::new(PermissionGrants::with_rules(
            &config.permissions.rules,
        )));

        let (endpoint_name, preferred_model) = if let Some(name) = endpoint {
            if config.endpoint(&name).is_none() {
                return Err(unknown_endpoint_error(&config, &name));
            }
            let model = config
                .endpoint(&name)
                .map(|endpoint| endpoint.model.clone());
            (name, model)
        } else if let Some((name, model)) = remembered_endpoint(&config, &saved_state) {
            (name, model)
        } else if let Some(meta) = store
            .latest_for_project(&project_dir)?
            .map(|session| session.meta)
            .filter(|meta| config.endpoint(&meta.endpoint).is_some())
        {
            let model = (!meta.model.trim().is_empty()).then_some(meta.model);
            (meta.endpoint, model)
        } else {
            let default = config.default_endpoint();
            (default.name.clone(), Some(default.model.clone()))
        };
        let preferred_model = preferred_model
            .filter(|model| !model.trim().is_empty())
            .or_else(|| {
                config
                    .endpoint(&endpoint_name)
                    .map(|endpoint| endpoint.model.clone())
            });

        Ok(Self {
            config: RwLock::new(config),
            project_dir,
            resources: RwLock::new(resources),
            store,
            registry: RwLock::new(registry),
            endpoint_name: endpoint_name.clone(),
            preferred_endpoint: RwLock::new(endpoint_name),
            preferred_model: RwLock::new(preferred_model),
            config_path: resolved_config_path,
            state_path,
            permission_grants,
            subagent_tasks: Arc::new(crate::subagent::SubagentTaskManager::new()),
            auth,
            mcp,
        })
    }

    /// Path used for `/settings` persistence.
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// Path of the diagnostic trace file from `[trace]` configuration.
    pub fn trace_path(&self) -> PathBuf {
        self.config().trace_path()
    }

    /// Initialise the process-wide diagnostic trace logger from `[trace]` plus
    /// CLI overrides. Returns the active trace path when tracing is enabled.
    pub fn init_trace(
        &self,
        force_enabled: bool,
        file_override: Option<PathBuf>,
    ) -> Result<Option<PathBuf>> {
        let config = self.config();
        if !(force_enabled || file_override.is_some() || config.trace.enabled) {
            return Ok(None);
        }
        let path = file_override.unwrap_or_else(|| config.trace_path());
        let path = crate::trace::init(&path, config.trace.preview_chars)?;
        Ok(Some(path))
    }

    /// Presentation-only working-tree summary for the project repository.
    /// Never included in the model context.
    pub fn git_status(&self) -> Option<crate::project::git::GitStatus> {
        crate::project::git::status(&self.project_dir)
    }

    /// Presentation-only unified diff for the project repository.
    pub fn git_diff(&self) -> Option<String> {
        crate::project::git::diff(&self.project_dir)
    }

    /// Credential store and login/logout orchestration.
    pub fn auth(&self) -> &AuthManager {
        &self.auth
    }

    fn config(&self) -> Config {
        self.config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn provider(&self, name: &str) -> Result<Arc<dyn crate::provider::Provider>> {
        self.registry
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .require(name)
    }
}
