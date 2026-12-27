//! Risk-based permission defaults.

use serde::{Deserialize, Serialize};

use crate::permission::PermissionRule;

use super::defaults::default_true;

/// Centralised, risk-based approval settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionConfig {
    #[serde(default = "default_true")]
    pub allow_repo_reads: bool,
    #[serde(default = "default_true")]
    pub allow_repo_writes: bool,
    #[serde(default)]
    pub allow_outside_repo: bool,
    #[serde(default)]
    pub auto_approve_shell: bool,
    #[serde(default)]
    pub auto_approve_destructive: bool,
    /// Persistent tool/risk rules saved from approval prompts or the
    /// permissions modal. Rules only upgrade `Ask` to `Allow`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<PermissionRule>,
}

impl Default for PermissionConfig {
    fn default() -> Self {
        Self {
            allow_repo_reads: true,
            allow_repo_writes: true,
            allow_outside_repo: false,
            auto_approve_shell: false,
            auto_approve_destructive: false,
            rules: Vec::new(),
        }
    }
}
