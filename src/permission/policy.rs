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

/// Details shown to the user when approval is required.
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub tool_name: String,
    pub risk: Risk,
    pub summary: String,
}

impl ApprovalRequest {
    pub fn new(tool_name: impl Into<String>, risk: Risk, args: &Value) -> Self {
        let tool_name = tool_name.into();
        let summary = summarize(&tool_name, args);
        Self {
            tool_name,
            risk,
            summary,
        }
    }
}

/// Applies the risk-based policy. Every tool call passes through here.
#[derive(Debug, Clone)]
pub struct PermissionLayer {
    config: PermissionConfig,
}

impl PermissionLayer {
    pub fn new(config: PermissionConfig) -> Self {
        Self { config }
    }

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
}
