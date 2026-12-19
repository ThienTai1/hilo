//! UI-agnostic prompts and events for interactive login flows.
//!
//! CLI and TUI clients implement [`AuthInteraction`] so provider-specific
//! OAuth and API-key flows stay in the auth module without depending on a
//! particular presentation layer.

use async_trait::async_trait;

use crate::error::Result;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthOption {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

impl AuthOption {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: None,
        }
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthPrompt {
    Text {
        message: String,
        placeholder: Option<String>,
    },
    Secret {
        message: String,
        placeholder: Option<String>,
    },
    Select {
        message: String,
        options: Vec<AuthOption>,
        default: Option<String>,
    },
    ManualCode {
        message: String,
        placeholder: Option<String>,
    },
}

impl AuthPrompt {
    pub fn message(&self) -> &str {
        match self {
            AuthPrompt::Text { message, .. }
            | AuthPrompt::Secret { message, .. }
            | AuthPrompt::Select { message, .. }
            | AuthPrompt::ManualCode { message, .. } => message,
        }
    }

    pub fn is_secret(&self) -> bool {
        matches!(self, AuthPrompt::Secret { .. })
    }

    pub fn placeholder(&self) -> Option<&str> {
        match self {
            AuthPrompt::Text { placeholder, .. }
            | AuthPrompt::Secret { placeholder, .. }
            | AuthPrompt::ManualCode { placeholder, .. } => placeholder.as_deref(),
            AuthPrompt::Select { .. } => None,
        }
    }

    pub fn text(message: impl Into<String>) -> Self {
        Self::Text {
            message: message.into(),
            placeholder: None,
        }
    }

    pub fn secret(message: impl Into<String>) -> Self {
        Self::Secret {
            message: message.into(),
            placeholder: None,
        }
    }

    pub fn manual_code(message: impl Into<String>, placeholder: impl Into<String>) -> Self {
        Self::ManualCode {
            message: message.into(),
            placeholder: Some(placeholder.into()),
        }
    }

    pub fn select(
        message: impl Into<String>,
        options: Vec<AuthOption>,
        default: Option<String>,
    ) -> Self {
        Self::Select {
            message: message.into(),
            options,
            default,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthEvent {
    /// A browser authorization URL to show the user.
    Url {
        url: String,
        instructions: Option<String>,
    },
    /// A device-code flow: show the code and where to enter it.
    DeviceCode {
        user_code: String,
        verification_uri: String,
        interval_seconds: Option<u64>,
        expires_in_seconds: Option<u64>,
    },
    Progress(String),
    Info(String),
}

/// Callbacks a login flow uses to talk to whichever client started it.
#[async_trait]
pub trait AuthInteraction: Send {
    async fn prompt(&mut self, prompt: AuthPrompt) -> Result<String>;

    fn notify(&mut self, event: AuthEvent);

    /// Whether the flow may try to launch the system browser.
    fn allow_browser(&self) -> bool {
        true
    }
}
