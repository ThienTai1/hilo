//! Session and persistent permission-rule management.

use crate::error::Result;

use super::App;

impl App {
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
    pub(super) fn sync_persistent_permission_rules(&self) {
        if let Err(error) = self.save_persistent_permission_rules() {
            tracing::warn!(%error, "cannot save persistent permission rules");
        }
    }
}
