use std::path::PathBuf;

use crate::agent::{Agent, AgentUi, TurnOutcome};
use crate::config::Config;
use crate::error::{HiloError, Result};
use crate::provider::{ProviderRegistry, build_registry};
use crate::resources::{self, ProjectResources};
use crate::session::{Session, SessionMeta, SessionStore};

/// Application/session runtime: wires configuration, providers, storage, and
/// the agent together. The CLI is only one client of this type.
pub struct App {
    pub config: Config,
    pub project_dir: PathBuf,
    pub resources: ProjectResources,
    pub store: SessionStore,
    pub registry: ProviderRegistry,
    pub endpoint_name: String,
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
            config,
            project_dir,
            resources,
            store,
            registry,
            endpoint_name,
        })
    }

    pub fn new_session(&self) -> Result<Session> {
        let endpoint = self.registry.require(&self.endpoint_name)?;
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

    pub async fn run_turn<U: AgentUi>(
        &self,
        session: &mut Session,
        input: &str,
        ui: &mut U,
    ) -> Result<TurnOutcome> {
        let provider = self.registry.require(&session.meta.endpoint)?;
        let agent = Agent::from_config(provider, &self.config, self.project_dir.clone());
        agent
            .run_turn(
                &self.store,
                session,
                input,
                self.resources.instructions.as_deref(),
                ui,
            )
            .await
    }
}
