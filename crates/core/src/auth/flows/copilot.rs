//! GitHub Copilot device-flow login, token exchange, and refresh.

use std::time::Duration;

use reqwest::Client;
use tokio::time::Instant;

use crate::error::{HiloError, Result};

use super::super::{
    Credential,
    interaction::{AuthEvent, AuthInteraction, AuthPrompt},
    oauth,
};
use super::http::{
    body_string, body_u64, error_detail, http_client, oauth_credential, read_response,
    response_error, send,
};
use super::{COPILOT_CLIENT_ID, COPILOT_USER_AGENT};

fn normalize_domain(input: &str) -> Result<Option<String>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let host = without_scheme.split('/').next().unwrap_or_default().trim();
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(HiloError::Auth(
            "Invalid GitHub Enterprise URL/domain".to_string(),
        ));
    }
    Ok(Some(host.to_string()))
}

pub fn copilot_base_url(token: &str, enterprise_domain: Option<&str>) -> String {
    if let Some(proxy) = token
        .split(';')
        .find_map(|part| part.trim().strip_prefix("proxy-ep="))
    {
        let api_host = proxy.replacen("proxy.", "api.", 1);
        return format!("https://{api_host}");
    }
    if let Some(domain) = enterprise_domain.filter(|domain| !domain.is_empty()) {
        return format!("https://copilot-api.{domain}");
    }
    "https://api.individual.githubcopilot.com".to_string()
}

pub(super) async fn login_github_copilot(
    interaction: &mut dyn AuthInteraction,
) -> Result<Credential> {
    let domain_input = interaction
        .prompt(AuthPrompt::Text {
            message: "GitHub Enterprise URL/domain (blank for github.com)".to_string(),
            placeholder: Some("company.ghe.com".to_string()),
        })
        .await?;
    let enterprise_domain = normalize_domain(&domain_input)?;
    let domain = enterprise_domain
        .clone()
        .unwrap_or_else(|| "github.com".to_string());
    let client = http_client()?;

    let response = send(
        client
            .post(format!("https://{domain}/login/device/code"))
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("User-Agent", COPILOT_USER_AGENT)
            .form(&[("client_id", COPILOT_CLIENT_ID), ("scope", "read:user")]),
        "GitHub device code request",
    )
    .await?;
    let response = read_response(response).await?;
    if !(200..300).contains(&response.status) {
        return Err(response_error("GitHub device code request", &response));
    }
    let device_code = body_string(&response.body, "device_code")
        .ok_or_else(|| HiloError::Auth("Invalid GitHub device code response".to_string()))?;
    let user_code = body_string(&response.body, "user_code")
        .ok_or_else(|| HiloError::Auth("Invalid GitHub device code response".to_string()))?;
    let verification_uri = body_string(&response.body, "verification_uri")
        .ok_or_else(|| HiloError::Auth("Invalid GitHub device code response".to_string()))?;
    let interval = body_u64(&response.body, "interval").unwrap_or(5).max(1);
    let expires_in = body_u64(&response.body, "expires_in").unwrap_or(900);
    oauth::present_device_code(
        interaction,
        user_code.clone(),
        verification_uri,
        Some(interval),
        Some(expires_in),
    );
    interaction.notify(AuthEvent::Progress(
        "Waiting for GitHub authorization...".to_string(),
    ));

    let deadline = Instant::now() + Duration::from_secs(expires_in);
    let mut interval_secs = interval;
    let github_access_token = loop {
        if Instant::now() >= deadline {
            return Err(HiloError::Auth(
                "GitHub device authorization timed out".to_string(),
            ));
        }
        oauth::wait_seconds(interval_secs).await;
        let response = send(
            client
                .post(format!("https://{domain}/login/oauth/access_token"))
                .header("Accept", "application/json")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("User-Agent", COPILOT_USER_AGENT)
                .form(&[
                    ("client_id", COPILOT_CLIENT_ID),
                    ("device_code", device_code.as_str()),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ]),
            "GitHub device token request",
        )
        .await?;
        let response = read_response(response).await?;
        if let Some(access) = body_string(&response.body, "access_token") {
            break access;
        }
        if let Some(error) = body_string(&response.body, "error") {
            if error == "authorization_pending" {
                continue;
            }
            if error == "slow_down" {
                interval_secs = body_u64(&response.body, "interval")
                    .unwrap_or(interval_secs + 5)
                    .max(1);
                continue;
            }
            let detail = error_detail(&response.body).unwrap_or(error);
            return Err(HiloError::Auth(format!(
                "GitHub device flow failed: {detail}"
            )));
        }
        if !(200..300).contains(&response.status) {
            return Err(response_error("GitHub device token request", &response));
        }
    };

    exchange_copilot_token(&client, &github_access_token, enterprise_domain.as_deref()).await
}

async fn exchange_copilot_token(
    client: &Client,
    github_access_token: &str,
    enterprise_domain: Option<&str>,
) -> Result<Credential> {
    let domain = enterprise_domain.unwrap_or("github.com");
    let url = format!("https://api.{domain}/copilot_internal/v2/token");
    exchange_copilot_token_at(client, &url, github_access_token, enterprise_domain).await
}

async fn exchange_copilot_token_at(
    client: &Client,
    token_url: &str,
    github_access_token: &str,
    enterprise_domain: Option<&str>,
) -> Result<Credential> {
    let response = send(
        client
            .get(token_url)
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {github_access_token}"))
            .header("User-Agent", COPILOT_USER_AGENT),
        "GitHub Copilot token request",
    )
    .await?;
    let response = read_response(response).await?;
    if !(200..300).contains(&response.status) {
        return Err(response_error("GitHub Copilot token request", &response));
    }
    let token = body_string(&response.body, "token")
        .ok_or_else(|| HiloError::Auth("Invalid Copilot token response".to_string()))?;
    let expires_at = body_u64(&response.body, "expires_at")
        .ok_or_else(|| HiloError::Auth("Invalid Copilot token response fields".to_string()))?;
    let mut credential = oauth_credential(
        token,
        github_access_token.to_string(),
        expires_at
            .saturating_mul(1000)
            .saturating_sub(5 * 60 * 1000),
    );
    if let Credential::Oauth { enterprise_url, .. } = &mut credential {
        *enterprise_url = enterprise_domain.map(str::to_string);
    }
    Ok(credential)
}

pub(super) async fn refresh_copilot(base: &Credential) -> Result<Credential> {
    let Credential::Oauth { enterprise_url, .. } = base else {
        return Err(HiloError::Auth(
            "GitHub Copilot credential is not OAuth".to_string(),
        ));
    };
    let domain = enterprise_url.as_deref().unwrap_or("github.com");
    let token_url = format!("https://api.{domain}/copilot_internal/v2/token");
    refresh_copilot_at(base, &token_url).await
}

pub(super) async fn refresh_copilot_at(base: &Credential, token_url: &str) -> Result<Credential> {
    let Credential::Oauth {
        refresh,
        enterprise_url,
        ..
    } = base
    else {
        return Err(HiloError::Auth(
            "GitHub Copilot credential is not OAuth".to_string(),
        ));
    };
    let client = http_client()?;
    let mut fresh =
        exchange_copilot_token_at(&client, token_url, refresh, enterprise_url.as_deref()).await?;
    if let (
        Credential::Oauth { extra, .. },
        Credential::Oauth {
            extra: old_extra, ..
        },
    ) = (&mut fresh, base)
    {
        for (key, value) in old_extra {
            if key != "enterpriseUrl" && key != "accountId" {
                extra.insert(key.clone(), value.clone());
            }
        }
    }
    Ok(fresh)
}
