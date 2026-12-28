//! Agent turn execution, skill expansion, and compaction.

use std::{fs, sync::Arc};

use crate::agent::{Agent, AgentUi, Cancellation, Steering, TurnOutcome};
use crate::config::Config;
use crate::error::{HiloError, Result};
use crate::provider::build_provider_with_auth;
use crate::session::Session;

use super::App;
use super::desktop::{desktop_backend, desktop_screenshot_dir};
use super::subagents::AppSubagentRunner;
use super::web_v2::{web_v2_backend, web_v2_computer_backend};

impl App {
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
        let steering = Steering::new();
        self.run_turn_with_steering(session, input, ui, cancellation, &steering)
            .await
    }

    /// Run one turn with cooperative cancellation and mid-turn steering.
    pub async fn run_turn_with_steering<U: AgentUi>(
        &self,
        session: &mut Session,
        input: &str,
        ui: &mut U,
        cancellation: &Cancellation,
        steering: &Steering,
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
        if config.desktop.enabled {
            tools.register(Arc::new(crate::tools::desktop::DesktopUseTool::new(
                desktop_backend(),
                desktop_screenshot_dir(&config),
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
            .run_turn_with_steering(
                &self.store,
                session,
                &input,
                resources.instructions.as_deref(),
                ui,
                cancellation,
                steering,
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
}
