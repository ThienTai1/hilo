//! Provider account dialog model: login/logout targeting a configured
//! provider id. Network and credential work stays in `hilo-core::auth`; this
//! model only tracks the dialog state.

/// What the account dialog is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountMode {
    Login,
    Logout,
}

/// State of the provider account dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountDialog {
    pub mode: AccountMode,
    pub provider: String,
    pub status: Option<String>,
}

impl AccountDialog {
    pub fn login(provider: impl Into<String>) -> Self {
        Self {
            mode: AccountMode::Login,
            provider: provider.into().trim().to_string(),
            status: None,
        }
    }

    pub fn logout(provider: impl Into<String>) -> Self {
        Self {
            mode: AccountMode::Logout,
            provider: provider.into().trim().to_string(),
            status: None,
        }
    }

    pub fn is_ready(&self) -> bool {
        !self.provider.is_empty()
    }

    pub fn title(&self) -> String {
        match self.mode {
            AccountMode::Login => format!("Log in to {}", self.provider),
            AccountMode::Logout => format!("Log out of {}", self.provider),
        }
    }

    /// Validate the provider token from dialog input before handing it to
    /// the core auth manager.
    pub fn validate(&self) -> std::result::Result<&str, String> {
        if self.provider.is_empty() {
            Err("enter a provider id, for example `openai` or `anthropic`".into())
        } else if !self
            .provider
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        {
            Err("provider id may only contain letters, digits, `-`, and `_`".into())
        } else {
            Ok(&self.provider)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_provider_ids() {
        assert!(AccountDialog::login("openai").validate().is_ok());
        assert!(AccountDialog::login("github-copilot").validate().is_ok());
        assert!(AccountDialog::login("").validate().is_err());
        assert!(AccountDialog::login("bad id").validate().is_err());
        assert_eq!(AccountDialog::logout("openai").title(), "Log out of openai");
    }
}
