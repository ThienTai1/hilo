//! Login and refresh dispatch across supported providers.

use crate::error::{HiloError, Result};

use super::super::{
    AuthMethodKind, Credential,
    interaction::{AuthInteraction, AuthPrompt},
    provider_spec,
};
use super::{anthropic, codex, copilot, google, openrouter};

pub async fn login_provider(
    provider: &str,
    method: AuthMethodKind,
    interaction: &mut dyn AuthInteraction,
) -> Result<Credential> {
    match method {
        AuthMethodKind::ApiKey => login_api_key(provider, interaction).await,
        AuthMethodKind::OAuth => match provider {
            "anthropic" => anthropic::login_anthropic(interaction).await,
            "openrouter" => openrouter::login_openrouter(interaction).await,
            "github-copilot" => copilot::login_github_copilot(interaction).await,
            "openai-codex" => codex::login_openai_codex(interaction).await,
            "google" => google::login_google(interaction).await,
            _ => Err(HiloError::Auth(format!(
                "provider '{provider}' does not support interactive sign-in"
            ))),
        },
    }
}

async fn login_api_key(
    provider: &str,
    interaction: &mut dyn AuthInteraction,
) -> Result<Credential> {
    let label = provider_spec(provider)
        .and_then(|spec| spec.api_key_label)
        .unwrap_or("API key");
    let value = interaction
        .prompt(AuthPrompt::Secret {
            message: format!("Enter {label}:"),
            placeholder: None,
        })
        .await?;
    let key = value.trim();
    if key.is_empty() {
        return Err(HiloError::Auth("API key cannot be empty".to_string()));
    }
    Ok(Credential::api_key(key))
}

pub async fn refresh_credential(provider: &str, credential: Credential) -> Result<Credential> {
    match provider {
        "anthropic" => anthropic::refresh_anthropic(&credential).await,
        "openrouter" => Ok(credential),
        "github-copilot" => copilot::refresh_copilot(&credential).await,
        "openai-codex" => codex::refresh_codex(&credential).await,
        "google" => google::refresh_google(&credential).await,
        other => Err(HiloError::Auth(format!(
            "provider '{other}' does not support OAuth token refresh"
        ))),
    }
}
