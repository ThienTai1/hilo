use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::interaction::QuestionRequest;
use crate::provider::ToolDefinition;

/// One observable step of a subagent run, forwarded to the host so clients
/// can show progress (tool that started/finished, final answer, etc.).
#[derive(Debug, Clone)]
pub enum SubagentActivity {
    /// A step description such as `read @path` or `plan`.
    Step(String),
    /// A tool call finished; `ok` is false when the tool reported an error.
    ToolFinished { name: String, ok: bool },
    /// Final answer text (also returned by `run`).
    Text(String),
}

/// Optional sink receiving [`SubagentActivity`] while a subagent runs.
#[derive(Clone)]
pub struct SubagentProgress(Arc<dyn Fn(SubagentActivity) + Send + Sync>);

impl std::fmt::Debug for SubagentProgress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SubagentProgress")
    }
}

impl SubagentProgress {
    pub fn new(f: impl Fn(SubagentActivity) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub fn emit(&self, activity: SubagentActivity) {
        (self.0)(activity);
    }
}

/// Request passed from `SubagentTool` to the host `SubagentRunner`.
#[derive(Debug, Clone)]
pub struct SubagentRequest {
    pub prompt: String,
    pub endpoint: Option<String>,
    /// Optional model override on the selected endpoint.
    pub model: Option<String>,
    pub read_only: bool,
    pub max_iterations: usize,
    /// Optional progress sink; `None` runs silently.
    pub progress: Option<SubagentProgress>,
}

/// Host capability that executes an isolated child agent turn.
#[async_trait]
pub trait SubagentRunner: Send + Sync + std::fmt::Debug {
    async fn run(&self, request: SubagentRequest) -> std::result::Result<String, String>;
}

/// Per-execution context. Tools never reach for global state.
#[derive(Debug, Clone)]
pub struct ToolContext {
    pub working_dir: PathBuf,
    pub timeout: Duration,
    pub max_output_bytes: usize,
    pub read_limit_lines: usize,
    /// Optional OS sandbox mode for `bash`.
    pub shell_sandbox: crate::config::ShellSandboxMode,
    pub subagent_runner: Option<Arc<dyn SubagentRunner>>,
    /// Optional per-turn file checkpoint recorder used by write/edit tools.
    pub checkpoint: Option<Arc<crate::checkpoint::CheckpointRecorder>>,
}

impl ToolContext {
    pub fn new(working_dir: PathBuf, runtime: &crate::config::RuntimeConfig) -> Self {
        // Canonicalize so symlinked roots (e.g. /var -> /private/var) compare
        // consistently with canonicalized file paths.
        let working_dir = working_dir.canonicalize().unwrap_or(working_dir);
        Self {
            working_dir,
            timeout: Duration::from_secs(runtime.tool_timeout_secs),
            max_output_bytes: runtime.max_tool_output_bytes,
            read_limit_lines: runtime.read_limit_lines,
            shell_sandbox: runtime.shell_sandbox,
            subagent_runner: None,
            checkpoint: None,
        }
    }

    pub fn with_subagent_runner(mut self, runner: Arc<dyn SubagentRunner>) -> Self {
        self.subagent_runner = Some(runner);
        self
    }

    pub fn with_checkpoint(
        mut self,
        checkpoint: Arc<crate::checkpoint::CheckpointRecorder>,
    ) -> Self {
        self.checkpoint = Some(checkpoint);
        self
    }

    /// Lexically resolve a path and require it to stay inside the repository.
    pub fn resolve(&self, raw: &str) -> std::result::Result<PathBuf, String> {
        let raw = if raw.trim().is_empty() { "." } else { raw };
        let candidate = self.working_dir.join(raw);
        let normalized = normalize(&candidate);
        if !normalized.starts_with(&self.working_dir) {
            return Err(format!("path '{raw}' escapes the repository root"));
        }
        Ok(normalized)
    }

    /// Resolve an existing path, following symlinks before the scope check.
    pub fn resolve_existing(&self, raw: &str) -> std::result::Result<PathBuf, String> {
        let path = self.resolve(raw)?;
        let canonical = path
            .canonicalize()
            .map_err(|e| format!("cannot resolve '{}': {e}", path.display()))?;
        if !canonical.starts_with(&self.working_dir) {
            return Err(format!("path '{raw}' escapes the repository root"));
        }
        Ok(canonical)
    }

    /// Resolve a path that may not exist yet, checking the nearest existing
    /// ancestor directory after following symlinks.
    pub fn resolve_for_write(&self, raw: &str) -> std::result::Result<PathBuf, String> {
        let path = self.resolve(raw)?;
        if path.exists() {
            return self.resolve_existing(raw);
        }
        let Some(name) = path.file_name() else {
            return Err(format!("invalid path '{raw}'"));
        };
        let mut ancestor = path.parent().unwrap_or(&self.working_dir).to_path_buf();
        while !ancestor.exists() {
            let Some(parent) = ancestor.parent() else {
                return Err(format!("cannot resolve parent of '{}'", path.display()));
            };
            ancestor = parent.to_path_buf();
        }
        let canonical_ancestor = ancestor
            .canonicalize()
            .map_err(|e| format!("cannot resolve parent of '{}': {e}", path.display()))?;
        if !canonical_ancestor.starts_with(&self.working_dir) {
            return Err(format!("path '{raw}' escapes the repository root"));
        }
        let suffix = path
            .strip_prefix(&ancestor)
            .map_err(|_| format!("cannot resolve parent of '{}'", path.display()))?;
        // `suffix` includes the not-yet-existing parent directories plus the
        // final file name; replace the existing prefix with its canonical form.
        if suffix.as_os_str().is_empty() || suffix.file_name() != Some(name) {
            return Err(format!("cannot resolve parent of '{}'", path.display()));
        }
        Ok(canonical_ancestor.join(suffix))
    }

    pub fn truncate(&self, text: &str) -> String {
        truncate_bytes(text, self.max_output_bytes)
    }
}

/// A structured tool outcome. Failures are returned to the model as results.
#[derive(Debug, Clone)]
pub struct ToolOutcome {
    pub content: String,
    pub is_error: bool,
    /// Optional presentation-only details, such as a file diff. Never added
    /// to the model's tool-result context or persisted in the session.
    pub ui_detail: Option<String>,
}

impl ToolOutcome {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            ui_detail: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: message.into(),
            is_error: true,
            ui_detail: None,
        }
    }

    pub fn with_ui_detail(mut self, detail: impl Into<String>) -> Self {
        self.ui_detail = Some(detail.into());
        self
    }
}

/// Coarse risk categories used by the central permission layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    /// Reads/searches inside the repository.
    ReadOnly,
    /// Creates or modifies files inside the repository.
    RepositoryWrite,
    /// Runs an ordinary shell command.
    Shell,
    /// Destructive or privilege-escalating command.
    Destructive,
    /// A call to an external MCP server whose side effects cannot be inferred
    /// safely from the tool schema.
    External,
}

/// A built-in or custom tool capability.
#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn parameters(&self) -> Value;

    /// Build a presentation-only preview shown in an approval prompt before
    /// the tool runs (for example a unified diff). Implementations must not
    /// modify files or perform other side effects.
    fn approval_preview(&self, _ctx: &ToolContext, _args: &Value) -> Option<String> {
        None
    }

    /// Return a structured user question when this tool needs interactive
    /// input instead of executing directly. The agent validates nothing here:
    /// a malformed request is returned as `Some(Err(message))` to the model.
    fn question(&self, _args: &Value) -> Option<std::result::Result<QuestionRequest, String>> {
        None
    }

    /// Classify the risk of this specific invocation.
    fn risk(&self, _args: &Value) -> Risk {
        Risk::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome;

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: self.description().to_string(),
            parameters: self.parameters(),
        }
    }
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Truncate on a UTF-8 boundary and append a marker.
pub fn truncate_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n...[truncated {} bytes]",
        &text[..end],
        text.len().saturating_sub(end)
    )
}

/// Common schema helper for a required string property.
pub fn required_string(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal() {
        let ctx = ToolContext {
            working_dir: PathBuf::from("/repo"),
            timeout: Duration::from_secs(1),
            max_output_bytes: 100,
            read_limit_lines: 10,
            shell_sandbox: crate::config::ShellSandboxMode::Off,
            subagent_runner: None,
            checkpoint: None,
        };
        assert!(ctx.resolve("src/main.rs").is_ok());
        assert!(ctx.resolve("../etc/passwd").is_err());
    }

    #[test]
    fn resolve_for_write_allows_new_nested_dirs_and_checks_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let ctx = ToolContext {
            working_dir: root.clone(),
            timeout: Duration::from_secs(1),
            max_output_bytes: 100,
            read_limit_lines: 10,
            shell_sandbox: crate::config::ShellSandboxMode::Off,
            subagent_runner: None,
            checkpoint: None,
        };
        assert_eq!(
            ctx.resolve_for_write("a/b/c.txt").unwrap(),
            root.join("a/b/c.txt")
        );

        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
            assert!(ctx.resolve_for_write("link/escape.txt").is_err());
        }
    }

    #[test]
    fn truncates_on_char_boundary() {
        let text = "héllo world";
        let truncated = truncate_bytes(text, 2);
        assert!(truncated.starts_with("h"));
        assert!(truncated.contains("truncated"));
    }
}
