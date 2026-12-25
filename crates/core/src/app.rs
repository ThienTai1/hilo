use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::agent::{Agent, AgentUi, Cancellation, TurnOutcome};
use crate::auth::AuthManager;
use crate::config::{Config, EditableSettings, EndpointConfig};
use crate::error::{HiloError, Result};
use crate::permission::PermissionGrants;
use crate::provider::{ProviderRegistry, build_provider_with_auth, build_registry_with_auth};
use crate::resources::{self, ProjectResources};
use crate::session::{SESSION_ARCHIVE_VERSION, Session, SessionArchive, SessionMeta, SessionStore};

/// Small persisted preference record stored next to the config file. It keeps
/// the last endpoint/model chosen by the user so new sessions do not silently
/// fall back to config defaults after a restart.
#[derive(Debug, Default, Serialize, Deserialize)]
struct AppState {
    #[serde(default)]
    last_endpoint: Option<String>,
    #[serde(default)]
    last_model: Option<String>,
}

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

    pub fn new_session(&self) -> Result<Session> {
        let config = self.config();
        let preferred = self
            .preferred_endpoint
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let endpoint = config
            .endpoint(&preferred)
            .unwrap_or_else(|| config.default_endpoint());
        let endpoint_name = endpoint.name.clone();
        let preferred_model = self
            .preferred_model
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .filter(|model| !model.trim().is_empty());
        let model = preferred_model.unwrap_or_else(|| endpoint.model.clone());
        self.store
            .create(self.project_dir.clone(), endpoint_name, model)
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

    /// Full-text search across this project's saved session entry logs.
    pub fn search_sessions(&self, query: &str) -> Result<Vec<crate::session::SessionSearchHit>> {
        self.store.search_for_project(&self.project_dir, query)
    }

    /// Restore a session by full id or an unambiguous id prefix.
    pub fn resume_session(&self, query: &str) -> Result<Session> {
        let query = query.trim();
        if query.is_empty() {
            return Err(HiloError::Session("session id must not be empty".into()));
        }
        let sessions = self.sessions()?;
        if let Some(meta) = sessions.iter().find(|meta| meta.id == query) {
            return self.load_session(&meta.id);
        }
        let matches: Vec<_> = sessions
            .iter()
            .filter(|meta| meta.id.starts_with(query))
            .collect();
        match matches.as_slice() {
            [meta] => self.load_session(&meta.id),
            [] => Err(HiloError::Session(format!("session '{query}' not found"))),
            _ => Err(HiloError::Session(format!(
                "session id prefix '{query}' matches {} sessions",
                matches.len()
            ))),
        }
    }

    /// Set or clear a session's display title and persist the metadata.
    pub fn rename_session(&self, session: &mut Session, title: Option<&str>) -> Result<()> {
        session.meta.set_title(title);
        self.store.save_meta(&mut session.meta)
    }

    /// Rename a saved session by full id or unique prefix, returning the
    /// updated metadata. Used by the TUI session picker without resuming it.
    pub fn rename_session_by_id(&self, query: &str, title: Option<&str>) -> Result<SessionMeta> {
        let mut session = self.resume_session(query)?;
        session.meta.set_title(title);
        self.store.save_meta(&mut session.meta)?;
        Ok(session.meta)
    }

    /// Delete a saved session by full id or unique prefix.
    pub fn delete_session(&self, query: &str) -> Result<SessionMeta> {
        let session = self.resume_session(query)?;
        self.store.delete(&session.meta.id)?;
        let _ = fs::remove_dir_all(self.checkpoint_root(&session.meta.id));
        Ok(session.meta)
    }

    /// Fork a session belonging to this project into a new independent
    /// session at its current tip. The source history is left untouched.
    pub fn fork_session(&self, source: &Session, title: Option<&str>) -> Result<Session> {
        self.ensure_project_session(source)?;
        self.store.fork(source, title)
    }

    /// Fork a session through the entry at `entry_index` (zero-based,
    /// inclusive). Completes trailing tool-call pairs when needed.
    pub fn fork_session_at(
        &self,
        source: &Session,
        entry_index: usize,
        title: Option<&str>,
    ) -> Result<Session> {
        self.ensure_project_session(source)?;
        self.store.fork_at(source, entry_index, title)
    }

    fn ensure_project_session(&self, session: &Session) -> Result<()> {
        if session.meta.project_dir != self.project_dir {
            return Err(HiloError::Session(format!(
                "session '{}' belongs to {}",
                session.meta.id,
                session.meta.project_dir.display()
            )));
        }
        Ok(())
    }

    fn checkpoint_root(&self, session_id: &str) -> PathBuf {
        self.store.root().join("checkpoints").join(session_id)
    }

    /// Restore files changed by the most recent turn that wrote files through
    /// `write`/`edit`, removing that checkpoint so repeated `/undo` walks back.
    pub fn undo_last_turn(&self, session: &Session) -> Result<crate::checkpoint::UndoOutcome> {
        self.ensure_project_session(session)?;
        crate::checkpoint::undo_last(&self.checkpoint_root(&session.meta.id), &self.project_dir)
    }

    /// Default export path inside the project when no explicit path is given.
    pub fn default_export_path(&self, session: &Session) -> PathBuf {
        let short: String = session.meta.id.chars().take(8).collect();
        self.project_dir.join(format!("hilo-session-{short}.json"))
    }

    /// Write a portable JSON archive for a session.
    pub fn export_session(&self, session: &Session, path: &Path) -> Result<PathBuf> {
        let path = expand_tilde(path);
        let archive = SessionArchive {
            version: SESSION_ARCHIVE_VERSION,
            exported_at: Utc::now(),
            session: session.clone(),
        };
        let raw = serde_json::to_string_pretty(&archive)?;
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        let file_name = path.file_name().ok_or_else(|| {
            HiloError::Session(format!("invalid export path '{}'", path.display()))
        })?;
        let tmp = path.with_file_name(format!("{}.tmp", file_name.to_string_lossy()));
        fs::write(&tmp, raw)?;
        fs::rename(&tmp, &path)?;
        Ok(path)
    }

    /// Import a session archive (or bare session JSON) as a new local session
    /// bound to this project. The archive is never written over an existing id.
    pub fn import_session(&self, path: &Path) -> Result<Session> {
        let path = expand_tilde(path);
        let raw = fs::read_to_string(&path).map_err(|error| {
            HiloError::Session(format!(
                "cannot read session archive '{}': {error}",
                path.display()
            ))
        })?;
        let session = match serde_json::from_str::<SessionArchive>(&raw) {
            Ok(archive) => {
                if archive.version != SESSION_ARCHIVE_VERSION {
                    return Err(HiloError::Session(format!(
                        "unsupported session archive version {} (expected {})",
                        archive.version, SESSION_ARCHIVE_VERSION
                    )));
                }
                archive.session
            }
            Err(archive_error) => serde_json::from_str::<Session>(&raw).map_err(|_| {
                HiloError::Session(format!(
                    "invalid session archive '{}': {archive_error}",
                    path.display()
                ))
            })?,
        };
        self.store.import(session, self.project_dir.clone())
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

    /// Snapshot of the project instructions and skills currently in use.
    pub fn resources(&self) -> ProjectResources {
        self.resources
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Rescan instruction files and skills from the project directory.
    /// Existing sessions keep their history; later turns use the fresh set.
    pub fn reload_resources(&self) -> ProjectResources {
        let fresh = resources::load(&self.project_dir);
        *self
            .resources
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = fresh.clone();
        fresh
    }

    /// Create a starter `AGENTS.md` from the current project layout. Refuses
    /// to overwrite an existing file.
    pub fn init_project_instructions(&self) -> Result<PathBuf> {
        let path = self.project_dir.join("AGENTS.md");
        if path.exists() {
            return Err(HiloError::Config(
                "AGENTS.md already exists; edit it and run /reload".into(),
            ));
        }
        let content = resources::generate_initial_agents(&self.project_dir);
        fs::write(&path, content).map_err(|error| {
            HiloError::Config(format!("cannot write '{}': {error}", path.display()))
        })?;
        self.reload_resources();
        Ok(path)
    }

    fn pinned_list_path(&self) -> PathBuf {
        resources::project_config_dir(&self.project_dir).join("pinned")
    }

    fn project_relative_path(&self, raw: &str) -> Result<String> {
        let raw = raw.trim().trim_matches(['"', '\'']);
        if raw.is_empty() {
            return Err(HiloError::Config("file path must not be empty".into()));
        }
        let candidate = if Path::new(raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            self.project_dir.join(raw)
        };
        let canonical = candidate.canonicalize().map_err(|error| {
            HiloError::Config(format!("cannot resolve '{}': {error}", candidate.display()))
        })?;
        if !canonical.starts_with(&self.project_dir) {
            return Err(HiloError::Config(format!(
                "path '{raw}' escapes the repository root"
            )));
        }
        if !canonical.is_file() {
            return Err(HiloError::Config(format!("'{raw}' is not a file")));
        }
        let relative = canonical
            .strip_prefix(&self.project_dir)
            .map_err(|_| HiloError::Config(format!("path '{raw}' escapes the repository root")))?;
        Ok(relative.to_string_lossy().replace('\\', "/"))
    }

    /// Add a repository file to `.hilo/pinned` and reload project instructions
    /// so its contents are included in subsequent turns.
    pub fn pin_project_file(&self, raw: &str) -> Result<String> {
        let relative = self.project_relative_path(raw)?;
        let list = self.pinned_list_path();
        let existing = fs::read_to_string(&list).unwrap_or_default();
        if existing
            .lines()
            .any(|line| line.split('#').next().unwrap_or("").trim() == relative)
        {
            return Ok(format!("{relative} is already pinned"));
        }
        if let Some(parent) = list.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut updated = existing;
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(&relative);
        updated.push('\n');
        fs::write(&list, updated)?;
        self.reload_resources();
        Ok(format!("pinned {relative}"))
    }

    /// Remove a repository file from `.hilo/pinned` and reload instructions.
    pub fn unpin_project_file(&self, raw: &str) -> Result<String> {
        let relative = self.project_relative_path(raw).or_else(|_| {
            let raw = raw.trim().trim_matches(['"', '\'']);
            let normalized = raw.trim_start_matches("./");
            if normalized.is_empty() || normalized.contains("..") {
                return Err(HiloError::Config(format!("invalid pinned path '{raw}'")));
            }
            Ok(normalized.replace('\\', "/"))
        })?;
        let list = self.pinned_list_path();
        let existing = fs::read_to_string(&list).unwrap_or_default();
        let mut kept = Vec::new();
        let mut removed = false;
        for line in existing.lines() {
            let path_part = line.split('#').next().unwrap_or("").trim();
            if path_part == relative {
                removed = true;
                continue;
            }
            kept.push(line);
        }
        if !removed {
            return Ok(format!("{relative} was not pinned"));
        }
        let mut updated = kept.join("\n");
        if !updated.is_empty() {
            updated.push('\n');
        }
        fs::write(&list, updated)?;
        self.reload_resources();
        Ok(format!("unpinned {relative}"))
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

    /// Credential store and login/logout orchestration.
    pub fn auth(&self) -> &AuthManager {
        &self.auth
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

    /// Snapshot of session-scoped "Always Allow" grants for presentation.
    pub fn permission_grant_list(&self) -> Vec<(String, crate::tools::Risk)> {
        self.permission_grants
            .lock()
            .map(|grants| grants.entries())
            .unwrap_or_default()
    }

    /// Revoke one session-scoped grant. Returns whether it existed.
    pub fn revoke_permission_grant(&self, tool_name: &str, risk: crate::tools::Risk) -> bool {
        self.permission_grants
            .lock()
            .map(|mut grants| grants.revoke(tool_name, risk))
            .unwrap_or(false)
    }

    /// Remove every session-scoped grant.
    pub fn clear_permission_grants(&self) {
        if let Ok(mut grants) = self.permission_grants.lock() {
            grants.clear();
        }
    }

    /// Snapshot of persistent permission rules loaded from configuration.
    pub fn persistent_permission_list(&self) -> Vec<(String, crate::tools::Risk)> {
        self.permission_grants
            .lock()
            .map(|grants| grants.persistent_entries())
            .unwrap_or_default()
    }

    /// Add a persistent rule and save it to configuration immediately.
    pub fn persist_permission_rule(&self, tool_name: &str, risk: crate::tools::Risk) -> Result<()> {
        if let Ok(mut grants) = self.permission_grants.lock() {
            grants.allow_persistent(tool_name.to_string(), risk);
        }
        self.save_persistent_permission_rules()
    }

    /// Remove one persistent rule and save configuration. Returns whether it
    /// existed.
    pub fn revoke_persistent_permission_rule(
        &self,
        tool_name: &str,
        risk: crate::tools::Risk,
    ) -> Result<bool> {
        let removed = self
            .permission_grants
            .lock()
            .map(|mut grants| grants.revoke_persistent(tool_name, risk))
            .unwrap_or(false);
        if removed {
            self.save_persistent_permission_rules()?;
        }
        Ok(removed)
    }

    /// Remove every persistent rule and save configuration.
    pub fn clear_persistent_permission_rules(&self) -> Result<()> {
        if let Ok(mut grants) = self.permission_grants.lock() {
            grants.clear_persistent();
        }
        self.save_persistent_permission_rules()
    }

    fn save_persistent_permission_rules(&self) -> Result<()> {
        let entries = self.persistent_permission_list();
        let rules: Vec<crate::permission::PermissionRule> = entries
            .into_iter()
            .map(|(tool, risk)| crate::permission::PermissionRule { tool, risk })
            .collect();
        let mut config = self.config();
        if config.permissions.rules == rules {
            return Ok(());
        }
        config.permissions.rules = rules;
        config.save(&self.config_path)?;
        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
        Ok(())
    }

    /// Persist any rules added during a turn (for example by answering an
    /// approval prompt with "always allow and save"). Failures are logged so a
    /// completed turn is not reported as failed after its work already ran.
    fn sync_persistent_permission_rules(&self) {
        if let Err(error) = self.save_persistent_permission_rules() {
            tracing::warn!(%error, "cannot save persistent permission rules");
        }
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
        let input = self.expand_skill_command(input)?;
        let config = self.config();
        let resources = self.resources();
        let context_window = self
            .context_window(&session.meta.endpoint, &session.meta.model)
            .await;
        let provider = self.provider_for_session(&config, session)?;
        let checkpoint = Arc::new(crate::checkpoint::CheckpointRecorder::new(
            self.checkpoint_root(&session.meta.id),
            self.project_dir.clone(),
        ));
        let runner = Arc::new(AppSubagentRunner {
            config: config.clone(),
            project_dir: self.project_dir.clone(),
            permission_grants: Arc::clone(&self.permission_grants),
            default_endpoint: session.meta.endpoint.clone(),
            instructions: resources.instructions.clone(),
            skills: resources.skills.clone(),
            cancellation: cancellation.clone(),
            checkpoint: Some(Arc::clone(&checkpoint)),
        });
        let mcp_tools = self.mcp.active_registry().await?;
        let mut tools = crate::tools::default_registry();
        tools.register(Arc::new(crate::tools::subagent::SubagentTool));
        if resources
            .skills
            .iter()
            .any(|skill| !skill.disable_model_invocation)
        {
            tools.register(Arc::new(crate::tools::skill::LoadSkillTool::new(
                resources.skills.clone(),
            )));
        }
        tools.extend(mcp_tools);
        if config.web_v2.enabled {
            tools.register(Arc::new(crate::tools::web_v2::WebSearchV2Tool::new(
                web_v2_backend(&config),
                config.web_v2.search_engine.clone(),
            )));
            tools.register(Arc::new(crate::tools::web_v2::ComputerUseTool::new(
                web_v2_computer_backend(&config),
            )));
        }
        let agent = Agent::from_config_with_grants(
            provider,
            &config,
            self.project_dir.clone(),
            Arc::clone(&self.permission_grants),
        )
        .with_tools(tools)
        .with_subagent_runner(runner)
        .with_checkpoint(Arc::clone(&checkpoint))
        .with_context_window(context_window);
        let result = agent
            .run_turn_with_cancel(
                &self.store,
                session,
                &input,
                resources.instructions.as_deref(),
                ui,
                cancellation,
            )
            .await;
        let checkpoint_result = checkpoint.finish();
        self.sync_persistent_permission_rules();
        let outcome = result?;
        checkpoint_result?;
        session
            .meta
            .metrics
            .record(outcome.tool_calls, &outcome.total_usage, outcome.elapsed);
        self.store.save_meta(&mut session.meta)?;
        Ok(outcome)
    }

    /// Expand an explicit `/skills <name> [request]` invocation. The skill body
    /// is loaded only for this turn, keeping the ordinary context small.
    /// `/skill:<name>` remains accepted as a legacy alias.
    pub fn expand_skill_command(&self, input: &str) -> Result<String> {
        let trimmed = input.trim_start();
        let Some(command) = trimmed
            .strip_prefix("/skills ")
            .or_else(|| trimmed.strip_prefix("/skill:"))
        else {
            return Ok(input.to_string());
        };
        let mut parts = command.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or_default();
        let request = parts.next().unwrap_or_default().trim();
        let resources = self.resources();
        let skill = resources
            .skills
            .iter()
            .find(|skill| skill.name == name)
            .ok_or_else(|| {
                let available = resources
                    .skills
                    .iter()
                    .map(|skill| skill.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                crate::error::HiloError::Config(if available.is_empty() {
                    format!("unknown skill '{name}'; no skills were discovered")
                } else {
                    format!("unknown skill '{name}'; available skills: {available}")
                })
            })?;
        let instructions = fs::read_to_string(&skill.path).map_err(|error| {
            crate::error::HiloError::Config(format!(
                "cannot read skill '{}' at '{}': {error}",
                skill.name,
                skill.path.display()
            ))
        })?;
        let body = instructions
            .split_once("---")
            .and_then(|(_, remainder)| remainder.split_once("---"))
            .map(|(_, body)| body.trim())
            .filter(|body| !body.is_empty())
            .ok_or_else(|| {
                crate::error::HiloError::Config(format!(
                    "skill '{}' has no instructions after its frontmatter",
                    skill.name
                ))
            })?;
        Ok(if request.is_empty() {
            format!("Follow this skill's instructions.\n\n{body}")
        } else {
            format!(
                "Follow this skill's instructions for the request below.\n\n{body}\n\nUser request: {request}"
            )
        })
    }

    /// Connect configured MCP servers and return their tool catalog.
    pub async fn mcp_catalog(&self) -> Result<Vec<crate::mcp::McpToolSummary>> {
        self.mcp.catalog().await
    }

    /// Enable or disable an MCP tool for this application session.
    pub async fn set_mcp_tool_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        self.mcp.toggle(name, enabled).await
    }

    /// Import MCP servers from the user's Codex configuration.
    pub fn import_codex_mcp(&self) -> Result<usize> {
        let path = dirs::home_dir()
            .ok_or_else(|| HiloError::Config("cannot find home directory".into()))?
            .join(".codex")
            .join("config.toml");
        let raw = fs::read_to_string(&path).map_err(|error| {
            HiloError::Config(format!(
                "cannot read Codex config {}: {error}",
                path.display()
            ))
        })?;
        let imported = crate::mcp::import_codex_config(&raw)?;
        let mut config = self
            .config
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let mut updated = config.clone();
        let mut added = 0;
        for server in &imported {
            if !updated
                .mcp
                .servers
                .iter()
                .any(|existing| existing.name == server.name)
            {
                updated.mcp.servers.push(server.clone());
                added += 1;
            }
        }
        updated.save(&self.config_path)?;
        self.mcp.add_servers(&imported)?;
        *config = updated;
        Ok(added)
    }

    pub fn clear_mcp_tools(&self) {
        self.mcp.clear_enabled();
    }

    /// Run a one-off isolated subagent turn (manually triggered by the user)
    /// without polluting the active session's persisted history.
    pub async fn run_subagent(
        &self,
        session: &Session,
        prompt: &str,
        endpoint: Option<&str>,
        cancellation: &Cancellation,
    ) -> Result<String> {
        self.run_subagent_with_model(session, prompt, endpoint, None, cancellation)
            .await
    }

    /// Run one isolated subagent turn with an optional endpoint model override.
    pub async fn run_subagent_with_model(
        &self,
        session: &Session,
        prompt: &str,
        endpoint: Option<&str>,
        model: Option<&str>,
        cancellation: &Cancellation,
    ) -> Result<String> {
        let config = self.config();
        let resources = self.resources();
        let runner = AppSubagentRunner {
            config,
            project_dir: self.project_dir.clone(),
            permission_grants: Arc::clone(&self.permission_grants),
            default_endpoint: session.meta.endpoint.clone(),
            instructions: resources.instructions.clone(),
            skills: resources.skills.clone(),
            cancellation: cancellation.clone(),
            checkpoint: None,
        };
        let result = crate::tools::types::SubagentRunner::run(
            &runner,
            crate::tools::types::SubagentRequest {
                prompt: prompt.to_string(),
                endpoint: endpoint.map(ToOwned::to_owned),
                model: model.map(ToOwned::to_owned),
                read_only: true,
                max_iterations: 8,
            },
        )
        .await
        .map_err(HiloError::Config);
        self.sync_persistent_permission_rules();
        result
    }

    /// Start a background subagent turn. The returned task id can be inspected
    /// with [`App::subagent_tasks`] or cancelled with [`App::cancel_subagent_task`].
    pub fn spawn_subagent_task(
        self: &Arc<Self>,
        session: &Session,
        prompt: String,
        endpoint: Option<String>,
        model: Option<String>,
    ) -> String {
        let (id, cancellation) =
            self.subagent_tasks
                .register(prompt.clone(), endpoint.clone(), model.clone());
        let app = Arc::clone(self);
        let session = session.clone();
        let manager = Arc::clone(&self.subagent_tasks);
        let task_id = id.clone();
        tokio::spawn(async move {
            let result = app
                .run_subagent_with_model(
                    &session,
                    &prompt,
                    endpoint.as_deref(),
                    model.as_deref(),
                    &cancellation,
                )
                .await
                .map_err(|error| error.to_string());
            let cancelled = cancellation.is_cancelled();
            manager.finish(&task_id, result, cancelled);
        });
        id
    }

    /// Snapshot of background subagent tasks in creation order.
    pub fn subagent_tasks(&self) -> Vec<crate::subagent::SubagentTaskSummary> {
        self.subagent_tasks.snapshot()
    }

    /// Request cancellation of a running background subagent task.
    pub fn cancel_subagent_task(&self, id: &str) -> bool {
        self.subagent_tasks.cancel(id)
    }

    /// Remove finished background subagent tasks. Returns the number removed.
    pub fn clear_finished_subagent_tasks(&self) -> usize {
        self.subagent_tasks.clear_finished()
    }

    /// Compact the session's active context into an appended summary note.
    /// The full history stays on disk; subsequent model requests replay only
    /// the summary and newer entries.
    pub async fn compact_session(
        &self,
        session: &mut Session,
        instructions: Option<&str>,
    ) -> Result<crate::agent::CompactionOutcome> {
        self.compact_session_with_cancel(session, instructions, &Cancellation::new())
            .await
    }

    /// Compact the session with cooperative cancellation.
    pub async fn compact_session_with_cancel(
        &self,
        session: &mut Session,
        instructions: Option<&str>,
        cancellation: &Cancellation,
    ) -> Result<crate::agent::CompactionOutcome> {
        self.ensure_project_session(session)?;
        let config = self.config();
        let resources = self.resources();
        let provider = self.provider_for_session(&config, session)?;
        let runner = Arc::new(AppSubagentRunner {
            config: config.clone(),
            project_dir: self.project_dir.clone(),
            permission_grants: Arc::clone(&self.permission_grants),
            default_endpoint: session.meta.endpoint.clone(),
            instructions: resources.instructions.clone(),
            skills: resources.skills.clone(),
            cancellation: cancellation.clone(),
            checkpoint: None,
        });
        let agent = Agent::from_config_with_grants(
            provider,
            &config,
            self.project_dir.clone(),
            Arc::clone(&self.permission_grants),
        )
        .with_subagent_runner(runner);
        agent
            .compact_with_cancel(&self.store, session, instructions, cancellation)
            .await
    }

    fn provider_for_session(
        &self,
        config: &Config,
        session: &Session,
    ) -> Result<Arc<dyn crate::provider::Provider>> {
        let endpoint = config.endpoint(&session.meta.endpoint).ok_or_else(|| {
            HiloError::Config(format!("unknown endpoint '{}'", session.meta.endpoint))
        })?;
        if endpoint.model == session.meta.model {
            self.provider(&session.meta.endpoint)
        } else {
            let mut session_endpoint = endpoint.clone();
            session_endpoint.model = session.meta.model.clone();
            build_provider_with_auth(&session_endpoint, self.auth.clone())
        }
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

    /// Update the in-memory preference and persist it for future launches.
    fn remember_selection(&self, endpoint: &str, model: &str) {
        *self
            .preferred_endpoint
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = endpoint.to_string();
        *self
            .preferred_model
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(model.to_string());
        save_app_state(
            &self.state_path,
            &AppState {
                last_endpoint: Some(endpoint.to_string()),
                last_model: Some(model.to_string()),
            },
        );
    }
}

fn unknown_endpoint_error(config: &Config, name: &str) -> HiloError {
    HiloError::Config(format!(
        "unknown endpoint '{name}'; configured endpoints: {}",
        config
            .endpoints
            .iter()
            .map(|endpoint| endpoint.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// Prefer a saved selection only when its endpoint is still configured.
fn remembered_endpoint(config: &Config, state: &AppState) -> Option<(String, Option<String>)> {
    let endpoint = state
        .last_endpoint
        .as_deref()
        .filter(|name| config.endpoint(name).is_some())?;
    let model = state
        .last_model
        .clone()
        .filter(|model| !model.trim().is_empty())
        .or_else(|| {
            config
                .endpoint(endpoint)
                .map(|endpoint| endpoint.model.clone())
        });
    Some((endpoint.to_string(), model))
}

fn load_app_state(path: &Path) -> AppState {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|error| {
            tracing::warn!(path = %path.display(), %error, "ignoring unreadable app state");
            AppState::default()
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => AppState::default(),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "could not read app state");
            AppState::default()
        }
    }
}

fn save_app_state(path: &Path, state: &AppState) {
    let result = (|| -> std::result::Result<(), String> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let raw = serde_json::to_string_pretty(state).map_err(|error| error.to_string())?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, raw).map_err(|error| error.to_string())?;
        fs::rename(&tmp, path).map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        tracing::warn!(path = %path.display(), %error, "could not persist last endpoint/model");
    }
}

fn expand_tilde(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| path.to_path_buf());
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    path.to_path_buf()
}

/// Build the CDP web-v2 configuration from `[web_v2]`.
fn web_v2_config(config: &Config) -> hilo_web_v2::Config {
    let timeout = Duration::from_secs(config.web_v2.timeout_secs.max(1));
    hilo_web_v2::Config {
        chrome_path: config.web_v2.chrome_path.clone(),
        search_engine: hilo_web_v2::SearchEngine::from_name(&config.web_v2.search_engine),
        headless: config.web_v2.headless,
        no_sandbox: config.web_v2.no_sandbox,
        timeout,
        launch_timeout: timeout.max(Duration::from_secs(15)),
    }
}

/// Build the CDP web-search backend from the `[web_v2]` configuration. Chrome
/// is launched lazily on the first search, so this never blocks or fails here.
fn web_v2_backend(config: &Config) -> Arc<dyn hilo_web_v2::SearchBackend> {
    Arc::new(hilo_web_v2::WebSearchV2::new(web_v2_config(config)))
}

/// Build the persistent CDP computer-use backend. Chrome is launched lazily on
/// the first `navigate` action and kept alive for the turn's later tool calls.
fn web_v2_computer_backend(config: &Config) -> Arc<dyn hilo_web_v2::ComputerBackend> {
    Arc::new(hilo_web_v2::WebComputerV2::new(web_v2_config(config)))
}

struct AppSubagentRunner {
    config: Config,
    project_dir: PathBuf,
    permission_grants: Arc<std::sync::Mutex<crate::permission::PermissionGrants>>,
    default_endpoint: String,
    instructions: Option<String>,
    skills: Vec<resources::Skill>,
    cancellation: Cancellation,
    checkpoint: Option<Arc<crate::checkpoint::CheckpointRecorder>>,
}

impl std::fmt::Debug for AppSubagentRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSubagentRunner")
            .field("default_endpoint", &self.default_endpoint)
            .finish()
    }
}

#[async_trait::async_trait]
impl crate::tools::types::SubagentRunner for AppSubagentRunner {
    async fn run(
        &self,
        request: crate::tools::types::SubagentRequest,
    ) -> std::result::Result<String, String> {
        let endpoint_name = request
            .endpoint
            .as_deref()
            .unwrap_or(&self.default_endpoint);
        let mut endpoint = self
            .config
            .endpoint(endpoint_name)
            .cloned()
            .ok_or_else(|| format!("unknown endpoint '{endpoint_name}'"))?;
        if let Some(model) = request
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
        {
            endpoint.model = model.to_string();
        }
        let provider = crate::provider::build_provider(&endpoint).map_err(|e| e.to_string())?;

        let store_dir = std::env::temp_dir().join("hilo-subagents");
        let store = SessionStore::new(store_dir);
        let mut child_session = Session::new(SessionMeta::new(
            self.project_dir.clone(),
            endpoint.name.clone(),
            endpoint.model.clone(),
        ));
        let mut tools = crate::tools::subagent_registry(request.read_only);
        if self
            .skills
            .iter()
            .any(|skill| !skill.disable_model_invocation)
        {
            tools.register(Arc::new(crate::tools::skill::LoadSkillTool::new(
                self.skills.clone(),
            )));
        }
        let agent = Agent::from_config_with_grants(
            provider,
            &self.config,
            self.project_dir.clone(),
            Arc::clone(&self.permission_grants),
        )
        .with_tools(tools)
        .with_max_iterations(request.max_iterations);
        let agent = match &self.checkpoint {
            Some(checkpoint) => agent.with_checkpoint(Arc::clone(checkpoint)),
            None => agent,
        };

        let mut ui = SubagentUi::default();
        agent
            .run_turn_with_cancel(
                &store,
                &mut child_session,
                &request.prompt,
                self.instructions.as_deref(),
                &mut ui,
                &self.cancellation,
            )
            .await
            .map_err(|e| e.to_string())?;

        Ok(ui.output)
    }
}

#[derive(Default)]
struct SubagentUi {
    output: String,
}

#[async_trait::async_trait]
impl AgentUi for SubagentUi {
    fn on_text(&mut self, text: &str) {
        self.output.push_str(text);
    }

    fn on_tool_start(
        &mut self,
        _call: &crate::provider::ToolCall,
        _scope: crate::agent::ToolScope,
    ) {
    }

    fn on_tool_result(
        &mut self,
        _call: &crate::provider::ToolCall,
        _outcome: &crate::tools::ToolOutcome,
        _scope: crate::agent::ToolScope,
    ) {
    }

    async fn approve(
        &mut self,
        _request: &crate::permission::ApprovalRequest,
    ) -> crate::permission::ApprovalDecision {
        crate::permission::ApprovalDecision::Allow
    }
}
