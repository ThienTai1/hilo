//! OpenAI Codex / ChatGPT browser and device-code login and refresh.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::error::{HiloError, Result};

use super::super::{
    Credential,
    interaction::{AuthEvent, AuthInteraction, AuthOption, AuthPrompt},
    oauth,
};
use super::http::{
    body_string, body_u64, http_client, oauth_credential, read_response, refresh_oauth,
    response_error, send,
};
use super::{
    CODEX_AUTHORIZE_URL, CODEX_CLIENT_ID, CODEX_DEVICE_REDIRECT_URI, CODEX_DEVICE_TIMEOUT_SECS,
    CODEX_DEVICE_TOKEN_URL, CODEX_DEVICE_USER_CODE_URL, CODEX_DEVICE_VERIFICATION_URI,
    CODEX_REDIRECT_URI, CODEX_SCOPE, CODEX_TOKEN_URL,
};

pub fn codex_account_id(token: &str) -> Option<String> {
    let payload = oauth::decode_jwt_payload(token)?;
    payload
        .get("https://api.openai.com/auth")
        .and_then(|auth| auth.get("chatgpt_account_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|account_id| !account_id.is_empty())
        .map(str::to_string)
}

pub(super) async fn login_openai_codex(
    interaction: &mut dyn AuthInteraction,
) -> Result<Credential> {
    let default = if interaction.allow_browser() {
        "browser"
    } else {
        "device_code"
    };
    let method = interaction
        .prompt(AuthPrompt::select(
            "Select OpenAI Codex login method:",
            vec![
                AuthOption::new("browser", "Browser login (default)"),
                AuthOption::new("device_code", "Device code login (headless)"),
            ],
            Some(default.to_string()),
        ))
        .await?;
    match method.as_str() {
        "browser" => codex_browser_login(interaction).await,
        "device_code" => codex_device_login(interaction).await,
        other => Err(HiloError::Auth(format!(
            "unknown OpenAI Codex login method '{other}'"
        ))),
    }
}

async fn codex_browser_login(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
    let pkce = oauth::generate_pkce()?;
    let state = oauth::random_hex(16)?;
    let callback = oauth::LoopbackCallback::bind(
        "127.0.0.1",
        1455,
        "/auth/callback",
        "localhost",
        Some(&state),
    )
    .await
    .ok();
    let query = oauth::build_query(&[
        ("response_type", "code"),
        ("client_id", CODEX_CLIENT_ID),
        ("redirect_uri", CODEX_REDIRECT_URI),
        ("scope", CODEX_SCOPE),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
        ("state", &state),
        ("id_token_add_organizations", "true"),
        ("codex_cli_simplified_flow", "true"),
        ("originator", "hilo"),
    ]);
    let url = format!("{CODEX_AUTHORIZE_URL}?{query}");
    oauth::present_url(
        interaction,
        url,
        Some("A browser window should open. Complete login to finish."),
    );
    let input = oauth::wait_for_code(
        interaction,
        callback,
        "Complete login in your browser, or paste the authorization code / redirect URL here:",
        CODEX_REDIRECT_URI,
        oauth::DEFAULT_LOGIN_TIMEOUT,
    )
    .await?;
    let code = match input {
        oauth::OAuthInput::Callback(code) => code,
        oauth::OAuthInput::Manual(raw) => {
            let parsed = oauth::parse_authorization_input(&raw);
            if let Some(actual) = &parsed.state
                && actual != &state
            {
                return Err(HiloError::Auth("OAuth state mismatch".to_string()));
            }
            parsed
                .code
                .ok_or_else(|| HiloError::Auth("Missing authorization code".to_string()))?
        }
    };
    exchange_codex_code(&code, &pkce.verifier, CODEX_REDIRECT_URI).await
}

async fn codex_device_login(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
    let client = http_client()?;
    let response = send(
        client
            .post(CODEX_DEVICE_USER_CODE_URL)
            .header("Content-Type", "application/json")
            .json(&json!({ "client_id": CODEX_CLIENT_ID })),
        "OpenAI Codex device code request",
    )
    .await?;
    let response = read_response(response).await?;
    if response.status == 404 {
        return Err(HiloError::Auth(
            "OpenAI Codex device code login is not enabled for this server. Use browser login or verify the server URL."
                .to_string(),
        ));
    }
    if !(200..300).contains(&response.status) {
        return Err(response_error(
            "OpenAI Codex device code request",
            &response,
        ));
    }
    let device_auth_id = body_string(&response.body, "device_auth_id")
        .ok_or_else(|| HiloError::Auth("Invalid OpenAI Codex device code response".to_string()))?;
    let user_code = body_string(&response.body, "user_code")
        .ok_or_else(|| HiloError::Auth("Invalid OpenAI Codex device code response".to_string()))?;
    let interval = body_u64(&response.body, "interval").unwrap_or(5).max(1);
    oauth::present_device_code(
        interaction,
        user_code.clone(),
        CODEX_DEVICE_VERIFICATION_URI.to_string(),
        Some(interval),
        Some(CODEX_DEVICE_TIMEOUT_SECS),
    );
    interaction.notify(AuthEvent::Progress(
        "Waiting for OpenAI authorization...".to_string(),
    ));

    let deadline = Instant::now() + Duration::from_secs(CODEX_DEVICE_TIMEOUT_SECS);
    let mut interval_secs = interval;
    let (code, code_verifier) = loop {
        if Instant::now() >= deadline {
            return Err(HiloError::Auth(
                "OpenAI Codex device authorization timed out".to_string(),
            ));
        }
        oauth::wait_seconds(interval_secs).await;
        let response = send(
            client
                .post(CODEX_DEVICE_TOKEN_URL)
                .header("Content-Type", "application/json")
                .json(&json!({
                    "device_auth_id": device_auth_id,
                    "user_code": user_code,
                })),
            "OpenAI Codex device authorization poll",
        )
        .await?;
        let status = response.status().as_u16();
        if status == 403 || status == 404 {
            continue;
        }
        let response = read_response(response).await?;
        if (200..300).contains(&response.status) {
            let authorization_code =
                body_string(&response.body, "authorization_code").ok_or_else(|| {
                    HiloError::Auth("Invalid OpenAI Codex device auth token response".to_string())
                })?;
            let code_verifier = body_string(&response.body, "code_verifier").ok_or_else(|| {
                HiloError::Auth("Invalid OpenAI Codex device auth token response".to_string())
            })?;
            break (authorization_code, code_verifier);
        }
        let error_code = response
            .body
            .get("error")
            .and_then(|error| {
                error.as_str().map(str::to_string).or_else(|| {
                    error
                        .get("code")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
            })
            .unwrap_or_default();
        match error_code.as_str() {
            "deviceauth_authorization_pending" => continue,
            "slow_down" => {
                interval_secs = interval_secs.saturating_add(5);
                continue;
            }
            _ => return Err(response_error("OpenAI Codex device auth", &response)),
        }
    };
    exchange_codex_code(&code, &code_verifier, CODEX_DEVICE_REDIRECT_URI).await
}

async fn exchange_codex_code(code: &str, verifier: &str, redirect_uri: &str) -> Result<Credential> {
    let client = http_client()?;
    let response = send(
        client
            .post(CODEX_TOKEN_URL)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", CODEX_CLIENT_ID),
                ("code", code),
                ("code_verifier", verifier),
                ("redirect_uri", redirect_uri),
            ]),
        "OpenAI Codex token exchange",
    )
    .await?;
    let response = read_response(response).await?;
    if !(200..300).contains(&response.status) {
        return Err(response_error("OpenAI Codex token exchange", &response));
    }
    codex_credential_from_response(None, &response.body)
}

fn codex_credential_from_response(base: Option<&Credential>, body: &Value) -> Result<Credential> {
    let access = body_string(body, "access_token").ok_or_else(|| {
        HiloError::Auth("OpenAI Codex token response missing access_token".to_string())
    })?;
    let refresh = body_string(body, "refresh_token").ok_or_else(|| {
        HiloError::Auth("OpenAI Codex token response missing refresh_token".to_string())
    })?;
    let expires_in = body_u64(body, "expires_in").ok_or_else(|| {
        HiloError::Auth("OpenAI Codex token response missing expires_in".to_string())
    })?;
    let account_id = codex_account_id(&access)
        .ok_or_else(|| HiloError::Auth("Failed to extract accountId from token".to_string()))?;
    let expires = oauth::expires_ms(expires_in, 0);
    Ok(match base {
        Some(base) => refresh_oauth(base, access, Some(refresh), expires, Some(account_id)),
        None => {
            let mut credential = oauth_credential(access, refresh, expires);
            if let Credential::Oauth {
                account_id: slot, ..
            } = &mut credential
            {
                *slot = Some(account_id);
            }
            credential
        }
    })
}

pub(super) async fn refresh_codex(base: &Credential) -> Result<Credential> {
    refresh_codex_at(base, CODEX_TOKEN_URL).await
}

pub(super) async fn refresh_codex_at(base: &Credential, token_url: &str) -> Result<Credential> {
    let Credential::Oauth { refresh, .. } = base else {
        return Err(HiloError::Auth(
            "OpenAI Codex credential is not OAuth".to_string(),
        ));
    };
    let client = http_client()?;
    let response = send(
        client
            .post(token_url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh),
                ("client_id", CODEX_CLIENT_ID),
            ]),
        "OpenAI Codex token refresh",
    )
    .await?;
    let response = read_response(response).await?;
    if !(200..300).contains(&response.status) {
        return Err(response_error("OpenAI Codex token refresh", &response));
    }
    codex_credential_from_response(Some(base), &response.body)
}
