use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

use crate::agent::{Agent, AgentUi, Cancellation, TurnOutcome};
use crate::config::{Config, EditableSettings, EndpointConfig};
use crate::error::{HiloError, Result};
use crate::permission::PermissionGrants;
use crate::provider::{ProviderRegistry, build_registry};
use crate::resources::{self, ProjectResources};
use crate::session::{Session, SessionMeta, SessionStore};

/// Presentation-neutral view of a configured endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointSummary {
    pub name: String,
    pub provider: String,
    pub model: String,
    pub thinking: bool,
    pub context_window: Option<usize>,
}

impl EndpointSummary {
    fn from_endpoint(endpoint: &EndpointConfig) -> Self {
        Self {
            name: endpoint.name.clone(),
            provider: endpoint.provider.as_str().to_string(),
            model: endpoint.model.clone(),
            thinking: endpoint.thinking,
            context_window: endpoint.context_window,
        }
    }
}

/// Application/session runtime: wires configuration, providers, storage, and
/// the agent together. The CLI is only one client of this type.
pub struct App {
    config: RwLock<Config>,
    pub project_dir: PathBuf,
    pub resources: ProjectResources,
    pub store: SessionStore,
    registry: RwLock<ProviderRegistry>,
    pub endpoint_name: String,
    /// File that settings writes go to. Explicit `--config` paths win;
    /// otherwise the platform default path is used.
    config_path: PathBuf,
    /// Session-scoped "Always Allow" grants. Agent Core owns the policy; the
    /// TUI only ever reports the user's choice.
    pub permission_grants: Arc<Mutex<PermissionGrants>>,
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
        let config = Config::load(config_path.as_deref())?;
        let endpoint_name = endpoint.unwrap_or_else(|| config.default_endpoint().name.clone());
        if config.endpoint(&endpoint_name).is_none() {
            return Err(HiloError::Config(format!(
                "unknown endpoint '{endpoint_name}'; configured endpoints: {}",
                config
                    .endpoints
                    .iter()
                    .map(|e| e.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }

        let registry = build_registry(&config)?;
        let store = SessionStore::new(config.sessions_dir());
        let resources = resources::load(&project_dir);

        Ok(Self {
            config: RwLock::new(config),
            project_dir,
            resources,
            store,
            registry: RwLock::new(registry),
            endpoint_name,
            config_path: resolved_config_path,
            permission_grants: Arc::new(Mutex::new(PermissionGrants::default())),
        })
    }

    pub fn new_session(&self) -> Result<Session> {
        let endpoint = self.provider(&self.endpoint_name)?;
        self.store.create(
            self.project_dir.clone(),
            self.endpoint_name.clone(),
            endpoint.model().to_string(),
        )
    }

    pub fn latest_session(&self) -> Result<Option<Session>> {
        self.store.latest_for_project(&self.project_dir)
    }

    pub fn load_session(&self, id: &str) -> Result<Session> {
        let session = self.store.load(id)?;
        if session.meta.project_dir != self.project_dir {
            return Err(HiloError::Session(format!(
                "session '{id}' belongs to {}",
                session.meta.project_dir.display()
            )));
        }
        Ok(session)
    }

    pub fn sessions(&self) -> Result<Vec<SessionMeta>> {
        self.store.for_project(&self.project_dir)
    }

    /// Path used for `/settings` persistence.
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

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

    pub async fn installed_ollama_models(&self, endpoint_name: &str) -> Result<Vec<String>> {
        let endpoint = self
            .config()
            .endpoint(endpoint_name)
            .cloned()
            .ok_or_else(|| HiloError::Config(format!("unknown endpoint '{endpoint_name}'")))?;
        if endpoint.provider != crate::config::ProviderKind::Ollama {
            return Ok(vec![endpoint.model]);
        }
        crate::provider::ollama::OllamaProvider::installed_models(&endpoint).await
    }

    /// Select an installed Ollama model for this session without changing config.
    pub fn select_ollama_model(&self, session: &mut Session, model: &str) -> Result<()> {
        let config = self.config();
        let endpoint = config.endpoint(&session.meta.endpoint).ok_or_else(|| {
            HiloError::Config(format!("unknown endpoint '{}'", session.meta.endpoint))
        })?;
        if endpoint.provider != crate::config::ProviderKind::Ollama {
            return Err(HiloError::Config(
                "installed model selection requires an Ollama endpoint".into(),
            ));
        }
        session.meta.model = model.to_owned();
        self.store.save_meta(&mut session.meta)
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
        Ok(EndpointSummary::from_endpoint(&endpoint))
    }

    /// Validate, persist, and apply an edited settings snapshot. Returns the
    /// file written so the client can report it.
    pub fn save_settings(&self, endpoint: &str, settings: &EditableSettings) -> Result<PathBuf> {
        let mut config = self.config();
        settings.apply(&mut config, endpoint)?;
        let registry = build_registry(&config)?;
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

    pub async fn run_turn<U: AgentUi>(
        &self,
        session: &mut Session,
        input: &str,
        ui: &mut U,
    ) -> Result<TurnOutcome> {
        self.run_turn_with_cancel(session, input, ui, &Cancellation::new())
            .await
    }

    pub async fn run_turn_with_cancel<U: AgentUi>(
        &self,
        session: &mut Session,
        input: &str,
        ui: &mut U,
        cancellation: &Cancellation,
    ) -> Result<TurnOutcome> {
        let config = self.config();
        let endpoint = config.endpoint(&session.meta.endpoint).ok_or_else(|| {
            HiloError::Config(format!("unknown endpoint '{}'", session.meta.endpoint))
        })?;
        let provider = if endpoint.model == session.meta.model {
            self.provider(&session.meta.endpoint)?
        } else {
            let mut session_endpoint = endpoint.clone();
            session_endpoint.model = session.meta.model.clone();
            crate::provider::build_provider(&session_endpoint)?
        };
        let agent = Agent::from_config_with_grants(
            provider,
            &config,
            self.project_dir.clone(),
            Arc::clone(&self.permission_grants),
        );
        agent
            .run_turn_with_cancel(
                &self.store,
                session,
                input,
                self.resources.instructions.as_deref(),
                ui,
                cancellation,
            )
            .await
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
