use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use serde_json::Value;

use crate::config::PermissionConfig;
use crate::tools::Risk;

/// The central approval decision for a tool invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

/// The answer a user gives to an approval prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// Allow this single invocation.
    Allow,
    /// Allow every future invocation of the same tool and risk for this session.
    AlwaysAllow,
    /// Deny this invocation.
    Reject,
}

impl ApprovalDecision {
    pub fn is_allowed(self) -> bool {
        matches!(
            self,
            ApprovalDecision::Allow | ApprovalDecision::AlwaysAllow
        )
    }
}

/// Session-scoped "Always Allow" grants. Kept in Agent Core, never in the TUI,
/// and never persisted across restarts.
#[derive(Debug, Default)]
pub struct PermissionGrants {
    allowed: HashSet<(String, Risk)>,
}

impl PermissionGrants {
    pub fn allow(&mut self, tool_name: impl Into<String>, risk: Risk) {
        self.allowed.insert((tool_name.into(), risk));
    }

    pub fn is_allowed(&self, tool_name: &str, risk: Risk) -> bool {
        self.allowed.contains(&(tool_name.to_string(), risk))
    }

    pub fn clear(&mut self) {
        self.allowed.clear();
    }

    pub fn len(&self) -> usize {
        self.allowed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.allowed.is_empty()
    }
}

/// Details shown to the user when approval is required.
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub id: String,
    pub tool_name: String,
    pub risk: Risk,
    pub summary: String,
    /// Structured arguments, so clients can show the full call safely.
    pub arguments: Value,
    /// Optional presentation-only detail, such as a unified diff preview.
    /// Never used to make the permission decision.
    pub ui_detail: Option<String>,
    /// Repository root the call will run in.
    pub working_dir: PathBuf,
}

impl ApprovalRequest {
    pub fn new(tool_name: impl Into<String>, risk: Risk, args: &Value) -> Self {
        let tool_name = tool_name.into();
        let summary = summarize(&tool_name, args);
        Self {
            id: format!("approval_{}", uuid::Uuid::new_v4().simple()),
            tool_name,
            risk,
            summary,
            arguments: args.clone(),
            ui_detail: None,
            working_dir: PathBuf::new(),
        }
    }

    pub fn with_working_dir(mut self, working_dir: impl Into<PathBuf>) -> Self {
        self.working_dir = working_dir.into();
        self
    }

    pub fn with_ui_detail(mut self, detail: impl Into<String>) -> Self {
        self.ui_detail = Some(detail.into());
        self
    }
}

/// Applies the risk-based policy. Every tool call passes through here.
#[derive(Debug, Clone)]
pub struct PermissionLayer {
    config: PermissionConfig,
    grants: Arc<Mutex<PermissionGrants>>,
}

impl PermissionLayer {
    pub fn new(config: PermissionConfig) -> Self {
        Self {
            config,
            grants: Arc::new(Mutex::new(PermissionGrants::default())),
        }
    }

    /// Build a layer that shares session-scoped grants with other turns.
    pub fn with_grants(config: PermissionConfig, grants: Arc<Mutex<PermissionGrants>>) -> Self {
        Self { config, grants }
    }

    pub fn grants(&self) -> Arc<Mutex<PermissionGrants>> {
        Arc::clone(&self.grants)
    }

    /// Base policy decision, before any session-scoped grants.
    pub fn decide(&self, risk: Risk) -> Decision {
        match risk {
            Risk::ReadOnly => {
                if self.config.allow_repo_reads {
                    Decision::Allow
                } else {
                    Decision::Ask
                }
            }
            Risk::RepositoryWrite => {
                if self.config.allow_repo_writes {
                    Decision::Allow
                } else {
                    Decision::Ask
                }
            }
            Risk::Shell => {
                if self.config.auto_approve_shell {
                    Decision::Allow
                } else {
                    Decision::Ask
                }
            }
            Risk::Destructive => {
                if self.config.auto_approve_destructive {
                    Decision::Allow
                } else {
                    Decision::Ask
                }
            }
            Risk::External => Decision::Ask,
        }
    }

    /// Policy plus session grants. A policy `Deny` always wins; a grant can
    /// only upgrade `Ask` to `Allow`.
    pub fn decide_for(&self, tool_name: &str, risk: Risk) -> Decision {
        match self.decide(risk) {
            Decision::Allow => Decision::Allow,
            Decision::Deny => Decision::Deny,
            Decision::Ask => {
                let granted = self
                    .grants
                    .lock()
                    .map(|grants| grants.is_allowed(tool_name, risk))
                    .unwrap_or(false);
                if granted {
                    Decision::Allow
                } else {
                    Decision::Ask
                }
            }
        }
    }

    /// Record an `Always Allow` grant for the active session.
    pub fn grant(&self, tool_name: impl Into<String>, risk: Risk) {
        if let Ok(mut grants) = self.grants.lock() {
            grants.allow(tool_name, risk);
        }
    }
}

fn summarize(tool_name: &str, args: &Value) -> String {
    if tool_name == "bash"
        && let Some(command) = args.get("command").and_then(Value::as_str)
    {
        return format!("run shell command: {command}");
    }

    let rendered = args.to_string();
    let rendered = if rendered.chars().count() > 160 {
        let short: String = rendered.chars().take(160).collect();
        format!("{short}…")
    } else {
        rendered
    };
    format!("call {tool_name} with {rendered}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_are_allowed_by_default() {
        let layer = PermissionLayer::new(PermissionConfig::default());
        assert_eq!(layer.decide(Risk::ReadOnly), Decision::Allow);
        assert_eq!(layer.decide(Risk::RepositoryWrite), Decision::Allow);
    }

    #[test]
    fn shell_and_destructive_require_approval_by_default() {
        let layer = PermissionLayer::new(PermissionConfig::default());
        assert_eq!(layer.decide(Risk::Shell), Decision::Ask);
        assert_eq!(layer.decide(Risk::Destructive), Decision::Ask);
    }

    #[test]
    fn auto_approve_flags_are_respected() {
        let config = PermissionConfig {
            auto_approve_shell: true,
            auto_approve_destructive: true,
            ..PermissionConfig::default()
        };
        let layer = PermissionLayer::new(config);
        assert_eq!(layer.decide(Risk::Shell), Decision::Allow);
        assert_eq!(layer.decide(Risk::Destructive), Decision::Allow);
    }

    #[test]
    fn always_allow_grants_only_the_same_tool_and_risk() {
        let layer = PermissionLayer::new(PermissionConfig::default());
        assert_eq!(layer.decide_for("bash", Risk::Shell), Decision::Ask);
        layer.grant("bash", Risk::Shell);
        assert_eq!(layer.decide_for("bash", Risk::Shell), Decision::Allow);
        assert_eq!(layer.decide_for("bash", Risk::Destructive), Decision::Ask);
        assert_eq!(layer.decide_for("write", Risk::Shell), Decision::Ask);
    }

    #[test]
    fn grants_can_be_shared_between_layers() {
        let first = PermissionLayer::new(PermissionConfig::default());
        let second = PermissionLayer::with_grants(PermissionConfig::default(), first.grants());
        first.grant("bash", Risk::Shell);
        assert_eq!(second.decide_for("bash", Risk::Shell), Decision::Allow);
    }
}
