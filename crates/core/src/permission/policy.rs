use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::PermissionConfig;
use crate::tools::Risk;

/// A user-managed permission rule persisted in configuration. A matching rule
/// upgrades the policy's `Ask` to `Allow` for that tool and risk only; an
/// explicit denial or policy restriction still applies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRule {
    pub tool: String,
    pub risk: Risk,
}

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
    /// Allow every future invocation of the same tool and risk and save the
    /// rule to the configuration file so it survives restarts.
    AlwaysAllowPersistent,
    /// Deny this invocation.
    Reject,
}

impl ApprovalDecision {
    pub fn is_allowed(self) -> bool {
        matches!(
            self,
            ApprovalDecision::Allow
                | ApprovalDecision::AlwaysAllow
                | ApprovalDecision::AlwaysAllowPersistent
        )
    }
}

/// "Always Allow" grants for the current session plus persisted rules loaded
/// from configuration. Session grants never persist; persistent rules are
/// managed through configuration and survive restarts.
#[derive(Debug, Default)]
pub struct PermissionGrants {
    allowed: HashSet<(String, Risk)>,
    persistent: HashSet<(String, Risk)>,
}

impl PermissionGrants {
    /// Seed the persistent rule set from configuration.
    pub fn with_rules(rules: &[PermissionRule]) -> Self {
        let mut grants = Self::default();
        for rule in rules {
            grants.allow_persistent(rule.tool.clone(), rule.risk);
        }
        grants
    }

    /// Allow every matching call for this session only.
    pub fn allow(&mut self, tool_name: impl Into<String>, risk: Risk) {
        self.allowed.insert((tool_name.into(), risk));
    }

    /// Allow every matching call across restarts; the caller is responsible for
    /// persisting this rule to configuration.
    pub fn allow_persistent(&mut self, tool_name: impl Into<String>, risk: Risk) {
        self.persistent.insert((tool_name.into(), risk));
    }

    pub fn is_allowed(&self, tool_name: &str, risk: Risk) -> bool {
        let key = (tool_name.to_string(), risk);
        self.allowed.contains(&key) || self.persistent.contains(&key)
    }

    /// Snapshot of active session grants, sorted for stable presentation.
    pub fn entries(&self) -> Vec<(String, Risk)> {
        sorted_entries(&self.allowed)
    }

    /// Snapshot of persisted rules, sorted for stable presentation.
    pub fn persistent_entries(&self) -> Vec<(String, Risk)> {
        sorted_entries(&self.persistent)
    }

    /// Remove one session grant. Returns whether it existed.
    pub fn revoke(&mut self, tool_name: &str, risk: Risk) -> bool {
        self.allowed.remove(&(tool_name.to_string(), risk))
    }

    /// Remove one persistent rule. Returns whether it existed.
    pub fn revoke_persistent(&mut self, tool_name: &str, risk: Risk) -> bool {
        self.persistent.remove(&(tool_name.to_string(), risk))
    }

    pub fn clear(&mut self) {
        self.allowed.clear();
    }

    pub fn clear_persistent(&mut self) {
        self.persistent.clear();
    }

    pub fn len(&self) -> usize {
        self.allowed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.allowed.is_empty()
    }

    pub fn persistent_len(&self) -> usize {
        self.persistent.len()
    }

    pub fn persistent_is_empty(&self) -> bool {
        self.persistent.is_empty()
    }
}

fn sorted_entries(entries: &HashSet<(String, Risk)>) -> Vec<(String, Risk)> {
    let mut entries: Vec<(String, Risk)> = entries.iter().cloned().collect();
    entries.sort_by(|(tool_a, risk_a), (tool_b, risk_b)| {
        tool_a
            .cmp(tool_b)
            .then_with(|| risk_rank(*risk_a).cmp(&risk_rank(*risk_b)))
    });
    entries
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
        let grants = Arc::new(Mutex::new(PermissionGrants::with_rules(&config.rules)));
        Self { config, grants }
    }

    /// Build a layer that shares session-scoped grants with other turns. Any
    /// persistent rules in `config` are merged into the shared grant set.
    pub fn with_grants(config: PermissionConfig, grants: Arc<Mutex<PermissionGrants>>) -> Self {
        if let Ok(mut grants) = grants.lock() {
            for rule in &config.rules {
                grants.allow_persistent(rule.tool.clone(), rule.risk);
            }
        }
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

    /// Record an `Always Allow` rule that the application should persist to
    /// configuration after the turn.
    pub fn grant_persistent(&self, tool_name: impl Into<String>, risk: Risk) {
        if let Ok(mut grants) = self.grants.lock() {
            grants.allow_persistent(tool_name, risk);
        }
    }
}

fn risk_rank(risk: Risk) -> u8 {
    match risk {
        Risk::ReadOnly => 0,
        Risk::RepositoryWrite => 1,
        Risk::Shell => 2,
        Risk::Destructive => 3,
        Risk::External => 4,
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
    fn grants_can_be_listed_revoked_and_cleared() {
        let layer = PermissionLayer::new(PermissionConfig::default());
        layer.grant("write", Risk::RepositoryWrite);
        layer.grant("bash", Risk::Shell);
        layer.grant("bash", Risk::Destructive);

        let entries = layer.grants().lock().unwrap().entries();
        assert_eq!(
            entries,
            vec![
                ("bash".to_string(), Risk::Shell),
                ("bash".to_string(), Risk::Destructive),
                ("write".to_string(), Risk::RepositoryWrite),
            ]
        );

        assert!(layer.grants().lock().unwrap().revoke("bash", Risk::Shell));
        assert!(!layer.grants().lock().unwrap().revoke("bash", Risk::Shell));
        assert_eq!(layer.decide_for("bash", Risk::Shell), Decision::Ask);
        assert_eq!(layer.decide_for("bash", Risk::Destructive), Decision::Allow);

        layer.grants().lock().unwrap().clear();
        assert!(layer.grants().lock().unwrap().is_empty());
    }

    #[test]
    fn persistent_rules_from_config_allow_matching_calls() {
        let config = PermissionConfig {
            allow_repo_reads: false,
            allow_repo_writes: false,
            rules: vec![
                PermissionRule {
                    tool: "bash".into(),
                    risk: Risk::Shell,
                },
                PermissionRule {
                    tool: "write".into(),
                    risk: Risk::RepositoryWrite,
                },
            ],
            ..PermissionConfig::default()
        };
        let layer = PermissionLayer::new(config);
        assert_eq!(layer.decide_for("bash", Risk::Shell), Decision::Allow);
        assert_eq!(layer.decide_for("bash", Risk::Destructive), Decision::Ask);
        assert_eq!(
            layer.decide_for("write", Risk::RepositoryWrite),
            Decision::Allow
        );
        assert_eq!(layer.decide_for("write", Risk::ReadOnly), Decision::Ask);
        assert_eq!(
            layer.decide_for("edit", Risk::RepositoryWrite),
            Decision::Ask
        );
    }

    #[test]
    fn persistent_grants_are_listed_revoked_and_cleared_separately() {
        let layer = PermissionLayer::new(PermissionConfig {
            allow_repo_writes: false,
            ..PermissionConfig::default()
        });
        layer.grant("bash", Risk::Shell);
        layer.grant_persistent("write", Risk::RepositoryWrite);

        let grants = layer.grants();
        assert_eq!(
            grants.lock().unwrap().entries(),
            vec![("bash".to_string(), Risk::Shell)]
        );
        assert_eq!(
            grants.lock().unwrap().persistent_entries(),
            vec![("write".to_string(), Risk::RepositoryWrite)]
        );
        assert_eq!(
            layer.decide_for("write", Risk::RepositoryWrite),
            Decision::Allow
        );

        assert!(
            grants
                .lock()
                .unwrap()
                .revoke_persistent("write", Risk::RepositoryWrite)
        );
        assert_eq!(
            layer.decide_for("write", Risk::RepositoryWrite),
            Decision::Ask
        );
        assert_eq!(grants.lock().unwrap().entries().len(), 1);

        grants.lock().unwrap().clear();
        assert!(grants.lock().unwrap().is_empty());
        assert!(grants.lock().unwrap().persistent_is_empty());
    }

    #[test]
    fn grants_can_be_shared_between_layers() {
        let first = PermissionLayer::new(PermissionConfig::default());
        let second = PermissionLayer::with_grants(PermissionConfig::default(), first.grants());
        first.grant("bash", Risk::Shell);
        assert_eq!(second.decide_for("bash", Risk::Shell), Decision::Allow);
    }
}
