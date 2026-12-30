//! Isolated subagent execution, background tasks, and subagent UI.

use std::{path::PathBuf, sync::Arc};

use crate::agent::{Agent, AgentUi, Cancellation};
use crate::config::Config;
use crate::error::{HiloError, Result};
use crate::resources;
use crate::session::{Session, SessionMeta, SessionStore};

use super::App;

impl App {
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
        self.run_subagent_with_model_progress(session, prompt, endpoint, model, cancellation, None)
            .await
    }

    /// Same as [`App::run_subagent_with_model`], forwarding live progress to
    /// `progress` (used by the TUI to show subagent activity).
    pub async fn run_subagent_with_model_progress(
        &self,
        session: &Session,
        prompt: &str,
        endpoint: Option<&str>,
        model: Option<&str>,
        cancellation: &Cancellation,
        progress: Option<crate::tools::types::SubagentProgress>,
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
                progress,
            },
        )
        .await;
        self.sync_persistent_permission_rules();
        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }
        result.map_err(HiloError::Config)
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
}

pub(super) struct AppSubagentRunner {
    pub(super) config: Config,
    pub(super) project_dir: PathBuf,
    pub(super) permission_grants: Arc<std::sync::Mutex<crate::permission::PermissionGrants>>,
    pub(super) default_endpoint: String,
    pub(super) instructions: Option<String>,
    pub(super) skills: Vec<resources::Skill>,
    pub(super) cancellation: Cancellation,
    pub(super) checkpoint: Option<Arc<crate::checkpoint::CheckpointRecorder>>,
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

        let mut ui = SubagentUi {
            output: String::new(),
            progress: request.progress.clone(),
            tools: 0,
        };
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

struct SubagentUi {
    output: String,
    progress: Option<crate::tools::types::SubagentProgress>,
    tools: usize,
}

#[async_trait::async_trait]
impl AgentUi for SubagentUi {
    fn on_text(&mut self, text: &str) {
        self.output.push_str(text);
    }

    fn on_tool_start(&mut self, call: &crate::provider::ToolCall, _scope: crate::agent::ToolScope) {
        if let Some(progress) = &self.progress {
            progress.emit(crate::tools::types::SubagentActivity::Step(
                describe_tool_call(call),
            ));
        }
    }

    fn on_tool_result(
        &mut self,
        call: &crate::provider::ToolCall,
        outcome: &crate::tools::ToolOutcome,
        _scope: crate::agent::ToolScope,
    ) {
        self.tools += 1;
        if let Some(progress) = &self.progress {
            let _ = call;
            progress.emit(crate::tools::types::SubagentActivity::ToolFinished {
                name: call.name.clone(),
                ok: !outcome.is_error,
            });
        }
    }

    async fn approve(
        &mut self,
        _request: &crate::permission::ApprovalRequest,
    ) -> crate::permission::ApprovalDecision {
        crate::permission::ApprovalDecision::Allow
    }
}

/// Compact one-line description of a subagent tool call, used for progress
/// lines such as `read @path` or `bash · cargo test`.
fn describe_tool_call(call: &crate::provider::ToolCall) -> String {
    let args = &call.arguments;
    let detail = match call.name.as_str() {
        "read" | "write" | "edit" => args
            .get("path")
            .and_then(|value| value.as_str())
            .map(|path| format!("@{path}")),
        "bash" => args
            .get("command")
            .and_then(|value| value.as_str())
            .map(|command| command.lines().next().unwrap_or(command).to_string()),
        "grep" => args
            .get("pattern")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        "glob" => args
            .get("pattern")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        "web_search" | "web_search_v2" => args
            .get("query")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        "web_fetch" => args
            .get("url")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        _ => None,
    };
    match detail {
        Some(detail) if !detail.is_empty() => format!("{} {detail}", call.name),
        _ => call.name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::describe_tool_call;
    use crate::provider::ToolCall;
    use serde_json::json;

    fn call(name: &str, args: serde_json::Value) -> ToolCall {
        ToolCall {
            id: "call_1".into(),
            name: name.into(),
            arguments: args,
        }
    }

    #[test]
    fn describe_tool_call_formats_common_tools() {
        assert_eq!(
            describe_tool_call(&call("read", json!({"path": "src/lib.rs"}))),
            "read @src/lib.rs"
        );
        assert_eq!(
            describe_tool_call(&call("bash", json!({"command": "cargo test\nmore"}))),
            "bash cargo test"
        );
        assert_eq!(describe_tool_call(&call("noop", json!({}))), "noop");
    }
}
