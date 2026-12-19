//! Provider login and token refresh flows.
//!
//! Each provider follows Pi's public OAuth/API-key flows. Network calls are
//! bounded by [`DEFAULT_TOKEN_TIMEOUT`]; login flows are bounded by
//! [`DEFAULT_LOGIN_TIMEOUT`]. Nothing here talks to a terminal: prompts and
//! progress go through [`AuthInteraction`].

use std::{env, time::Duration};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use reqwest::{Client, RequestBuilder};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use crate::error::{HiloError, Result};

use super::{
    AuthMethodKind, Credential,
    interaction::{AuthEvent, AuthInteraction, AuthOption, AuthPrompt},
    oauth, provider_spec,
};

const ANTHROPIC_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const ANTHROPIC_AUTHORIZE_URL: &str = "https://claude.ai/oauth/authorize";
const ANTHROPIC_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const ANTHROPIC_REDIRECT_URI: &str = "http://localhost:53692/callback";
const ANTHROPIC_COPY_CODE_REDIRECT_URI: &str = "https://platform.claude.com/oauth/code/callback";
const ANTHROPIC_SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";

const OPENROUTER_AUTHORIZE_URL: &str = "https://openrouter.ai/auth";
const OPENROUTER_TOKEN_URL: &str = "https://openrouter.ai/api/v1/auth/keys";

const COPILOT_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";
const COPILOT_USER_AGENT: &str = "GitHubCopilotChat/0.35.0";

const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const CODEX_AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
const CODEX_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const CODEX_REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
const CODEX_DEVICE_USER_CODE_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/usercode";
const CODEX_DEVICE_TOKEN_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/token";
const CODEX_DEVICE_VERIFICATION_URI: &str = "https://auth.openai.com/codex/device";
const CODEX_DEVICE_REDIRECT_URI: &str = "https://auth.openai.com/deviceauth/callback";
const CODEX_SCOPE: &str = "openid profile email offline_access";
const CODEX_DEVICE_TIMEOUT_SECS: u64 = 15 * 60;

const GOOGLE_AUTHORIZE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_QUOTA_SCOPE: &str = "https://www.googleapis.com/auth/generative-language.peruserquota";
const GOOGLE_SCOPES: &str =
    "openid email profile https://www.googleapis.com/auth/generative-language.peruserquota";

const OPENROUTER_FAR_FUTURE_EXPIRY: u64 = 9_007_199_254_740_991;

fn http_client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(oauth::DEFAULT_TOKEN_TIMEOUT)
        .build()?)
}

struct HttpResponse {
    status: u16,
    body: Value,
    raw: String,
}

async fn send(request: RequestBuilder, context: &str) -> Result<reqwest::Response> {
    request
        .send()
        .await
        .map_err(|error| HiloError::Auth(format!("{context} request failed: {error}")))
}

async fn read_response(response: reqwest::Response) -> Result<HttpResponse> {
    let status = response.status().as_u16();
    let raw = response.text().await?;
    let body = serde_json::from_str(&raw).unwrap_or_else(|_| json!({ "raw": raw.clone() }));
    Ok(HttpResponse { status, body, raw })
}

fn error_detail(body: &Value) -> Option<String> {
    for key in ["error_description", "message"] {
        if let Some(value) = body.get(key).and_then(Value::as_str)
            && !value.trim().is_empty()
        {
            return Some(value.trim().to_string());
        }
    }
    match body.get("error") {
        Some(Value::String(error)) => Some(error.clone()),
        Some(Value::Object(error)) => error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    }
}

fn response_error(context: &str, response: &HttpResponse) -> HiloError {
    let detail = error_detail(&response.body).unwrap_or_else(|| response.raw.trim().to_string());
    let detail = if detail.is_empty() {
        String::new()
    } else {
        format!(": {detail}")
    };
    HiloError::Auth(format!(
        "{context} failed (HTTP {}){detail}",
        response.status
    ))
}

fn body_string(body: &Value, key: &str) -> Option<String> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn body_u64(body: &Value, key: &str) -> Option<u64> {
    body.get(key).and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

fn oauth_credential(
    access: impl Into<String>,
    refresh: impl Into<String>,
    expires: u64,
) -> Credential {
    Credential::oauth(access, refresh, expires)
}

fn refresh_oauth(
    base: &Credential,
    access: impl Into<String>,
    refresh: Option<String>,
    expires: u64,
    account_id: Option<String>,
) -> Credential {
    match base {
        Credential::Oauth {
            refresh: old_refresh,
            account_id: old_account_id,
            enterprise_url,
            extra,
            ..
        } => Credential::Oauth {
            access: access.into(),
            refresh: refresh.unwrap_or_else(|| old_refresh.clone()),
            expires,
            account_id: account_id.or_else(|| old_account_id.clone()),
            enterprise_url: enterprise_url.clone(),
            extra: extra.clone(),
        },
        Credential::ApiKey { .. } => Credential::Oauth {
            access: access.into(),
            refresh: refresh.unwrap_or_default(),
            expires,
            account_id,
            enterprise_url: None,
            extra: Default::default(),
        },
    }
}

pub async fn login_provider(
    provider: &str,
    method: AuthMethodKind,
    interaction: &mut dyn AuthInteraction,
) -> Result<Credential> {
    match method {
        AuthMethodKind::ApiKey => login_api_key(provider, interaction).await,
        AuthMethodKind::OAuth => match provider {
            "anthropic" => login_anthropic(interaction).await,
            "openrouter" => login_openrouter(interaction).await,
            "github-copilot" => login_github_copilot(interaction).await,
            "openai-codex" => login_openai_codex(interaction).await,
            "google" => login_google(interaction).await,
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

// ---------------------------------------------------------------------------
// Anthropic (Claude Pro/Max)
// ---------------------------------------------------------------------------

async fn login_anthropic(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
    let default = if interaction.allow_browser() {
        "browser"
    } else {
        "copy_code"
    };
    let method = interaction
        .prompt(AuthPrompt::select(
            "Select Anthropic login method:",
            vec![
                AuthOption::new("browser", "Browser login (default)"),
                AuthOption::new("copy_code", "Copy code login (headless)"),
            ],
            Some(default.to_string()),
        ))
        .await?;
    match method.as_str() {
        "browser" => anthropic_browser_login(interaction).await,
        "copy_code" => anthropic_copy_code_login(interaction).await,
        other => Err(HiloError::Auth(format!(
            "unknown Anthropic login method '{other}'"
        ))),
    }
}

async fn anthropic_browser_login(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
    let pkce = oauth::generate_pkce()?;
    let callback = match oauth::LoopbackCallback::bind(
        "127.0.0.1",
        53692,
        "/callback",
        "localhost",
        Some(&pkce.verifier),
    )
    .await
    {
        Ok(callback) => Some(callback),
        Err(_) => oauth::LoopbackCallback::bind(
            "127.0.0.1",
            0,
            "/callback",
            "localhost",
            Some(&pkce.verifier),
        )
        .await
        .ok(),
    };
    let redirect_uri = callback
        .as_ref()
        .map(|callback| callback.redirect_uri.clone())
        .unwrap_or_else(|| ANTHROPIC_REDIRECT_URI.to_string());
    let query = oauth::build_query(&[
        ("code", "true"),
        ("client_id", ANTHROPIC_CLIENT_ID),
        ("response_type", "code"),
        ("redirect_uri", &redirect_uri),
        ("scope", ANTHROPIC_SCOPES),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
        ("state", &pkce.verifier),
    ]);
    let url = format!("{ANTHROPIC_AUTHORIZE_URL}?{query}");
    oauth::present_url(
        interaction,
        url,
        Some(
            "Complete login in your browser. If the browser is on another machine, paste the final redirect URL here.",
        ),
    );
    let input = oauth::wait_for_code(
        interaction,
        callback,
        "Complete login in your browser, or paste the authorization code / redirect URL here:",
        &redirect_uri,
        oauth::DEFAULT_LOGIN_TIMEOUT,
    )
    .await?;
    let (code, state) = match input {
        oauth::OAuthInput::Callback(code) => (code, pkce.verifier.clone()),
        oauth::OAuthInput::Manual(raw) => {
            let parsed = oauth::parse_authorization_input(&raw);
            if let Some(state) = &parsed.state
                && state != &pkce.verifier
            {
                return Err(HiloError::Auth("OAuth state mismatch".to_string()));
            }
            let code = parsed
                .code
                .ok_or_else(|| HiloError::Auth("Missing authorization code".to_string()))?;
            (code, parsed.state.unwrap_or_else(|| pkce.verifier.clone()))
        }
    };
    anthropic_exchange(&code, &state, &pkce.verifier, &redirect_uri, interaction).await
}

async fn anthropic_copy_code_login(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
    let pkce = oauth::generate_pkce()?;
    let query = oauth::build_query(&[
        ("code", "true"),
        ("client_id", ANTHROPIC_CLIENT_ID),
        ("response_type", "code"),
        ("redirect_uri", ANTHROPIC_COPY_CODE_REDIRECT_URI),
        ("scope", ANTHROPIC_SCOPES),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
        ("state", &pkce.verifier),
    ]);
    let url = format!("{ANTHROPIC_AUTHORIZE_URL}?{query}");
    oauth::present_url(
        interaction,
        url,
        Some(
            "Complete login in your browser, then copy the code Anthropic shows and paste it here.",
        ),
    );
    let raw = tokio::time::timeout(
        oauth::DEFAULT_LOGIN_TIMEOUT,
        interaction.prompt(AuthPrompt::manual_code(
            "Paste the code Anthropic shows after you sign in:",
            "code#state",
        )),
    )
    .await
    .map_err(|_| HiloError::Auth("OAuth login timed out".to_string()))??;
    let parsed = oauth::parse_authorization_input(&raw);
    if let Some(state) = &parsed.state
        && state != &pkce.verifier
    {
        return Err(HiloError::Auth("OAuth state mismatch".to_string()));
    }
    let code = parsed
        .code
        .ok_or_else(|| HiloError::Auth("Missing authorization code".to_string()))?;
    anthropic_exchange(
        &code,
        parsed.state.as_deref().unwrap_or(&pkce.verifier),
        &pkce.verifier,
        ANTHROPIC_COPY_CODE_REDIRECT_URI,
        interaction,
    )
    .await
}

async fn anthropic_exchange(
    code: &str,
    state: &str,
    verifier: &str,
    redirect_uri: &str,
    interaction: &mut dyn AuthInteraction,
) -> Result<Credential> {
    interaction.notify(AuthEvent::Progress(
        "Exchanging authorization code for tokens...".to_string(),
    ));
    let client = http_client()?;
    let response = send(
        client
            .post(ANTHROPIC_TOKEN_URL)
            .header("Accept", "application/json")
            .json(&json!({
                "grant_type": "authorization_code",
                "client_id": ANTHROPIC_CLIENT_ID,
                "code": code,
                "state": state,
                "redirect_uri": redirect_uri,
                "code_verifier": verifier,
            })),
        "Anthropic token exchange",
    )
    .await?;
    let response = read_response(response).await?;
    if !(200..300).contains(&response.status) {
        return Err(response_error("Anthropic token exchange", &response));
    }
    let access = body_string(&response.body, "access_token").ok_or_else(|| {
        HiloError::Auth("Anthropic token response has no access_token".to_string())
    })?;
    let refresh = body_string(&response.body, "refresh_token").unwrap_or_default();
    let expires_in = body_u64(&response.body, "expires_in").unwrap_or(3600);
    Ok(oauth_credential(
        access,
        refresh,
        oauth::expires_ms(expires_in, 300),
    ))
}

async fn refresh_anthropic(base: &Credential) -> Result<Credential> {
    refresh_anthropic_at(base, ANTHROPIC_TOKEN_URL).await
}

async fn refresh_anthropic_at(base: &Credential, token_url: &str) -> Result<Credential> {
    let Credential::Oauth { refresh, .. } = base else {
        return Err(HiloError::Auth(
            "Anthropic credential is not OAuth".to_string(),
        ));
    };
    let client = http_client()?;
    let response = send(
        client
            .post(token_url)
            .header("Accept", "application/json")
            .json(&json!({
                "grant_type": "refresh_token",
                "client_id": ANTHROPIC_CLIENT_ID,
                "refresh_token": refresh,
            })),
        "Anthropic token refresh",
    )
    .await?;
    let response = read_response(response).await?;
    if !(200..300).contains(&response.status) {
        return Err(response_error("Anthropic token refresh", &response));
    }
    let access = body_string(&response.body, "access_token").ok_or_else(|| {
        HiloError::Auth("Anthropic refresh response has no access_token".to_string())
    })?;
    let refresh_token = body_string(&response.body, "refresh_token");
    let expires_in = body_u64(&response.body, "expires_in").unwrap_or(3600);
    Ok(refresh_oauth(
        base,
        access,
        refresh_token,
        oauth::expires_ms(expires_in, 300),
        None,
    ))
}

// ---------------------------------------------------------------------------
// OpenRouter
// ---------------------------------------------------------------------------

async fn login_openrouter(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
    let pkce = oauth::generate_pkce()?;
    let path = format!("/oauth/callback/{}", uuid::Uuid::new_v4());
    let callback = oauth::LoopbackCallback::bind("127.0.0.1", 0, &path, "localhost", None).await?;
    let redirect_uri = callback.redirect_uri.clone();
    let query = oauth::build_query(&[
        ("callback_url", &redirect_uri),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
    ]);
    let url = format!("{OPENROUTER_AUTHORIZE_URL}?{query}");
    interaction.notify(AuthEvent::Progress(format!(
        "Listening for OpenRouter OAuth callback on {redirect_uri}"
    )));
    oauth::present_url(
        interaction,
        url,
        Some(
            "Complete sign-in in your browser. If the browser is on another machine, paste the final redirect URL here.",
        ),
    );
    let input = oauth::wait_for_code(
        interaction,
        Some(callback),
        "Complete sign-in in your browser, or paste the authorization code / redirect URL here:",
        &redirect_uri,
        oauth::DEFAULT_LOGIN_TIMEOUT,
    )
    .await?;
    let code = match input {
        oauth::OAuthInput::Callback(code) => code,
        oauth::OAuthInput::Manual(raw) => oauth::parse_authorization_input(&raw)
            .code
            .ok_or_else(|| HiloError::Auth("Missing authorization code".to_string()))?,
    };
    interaction.notify(AuthEvent::Progress(
        "Exchanging authorization code for an API key...".to_string(),
    ));
    let client = http_client()?;
    let response = send(
        client
            .post(OPENROUTER_TOKEN_URL)
            .header("Accept", "application/json")
            .json(&json!({
                "code": code,
                "code_verifier": pkce.verifier,
                "code_challenge_method": "S256",
            })),
        "OpenRouter OAuth key exchange",
    )
    .await?;
    let response = read_response(response).await?;
    if !(200..300).contains(&response.status) {
        return Err(response_error("OpenRouter OAuth key exchange", &response));
    }
    let key = body_string(&response.body, "key").ok_or_else(|| {
        HiloError::Auth("OpenRouter OAuth response carries no \"key\"".to_string())
    })?;
    Ok(oauth_credential(key, "", OPENROUTER_FAR_FUTURE_EXPIRY))
}

// ---------------------------------------------------------------------------
// GitHub Copilot
// ---------------------------------------------------------------------------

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

async fn login_github_copilot(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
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

async fn refresh_copilot(base: &Credential) -> Result<Credential> {
    let Credential::Oauth { enterprise_url, .. } = base else {
        return Err(HiloError::Auth(
            "GitHub Copilot credential is not OAuth".to_string(),
        ));
    };
    let domain = enterprise_url.as_deref().unwrap_or("github.com");
    let token_url = format!("https://api.{domain}/copilot_internal/v2/token");
    refresh_copilot_at(base, &token_url).await
}

async fn refresh_copilot_at(base: &Credential, token_url: &str) -> Result<Credential> {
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

// ---------------------------------------------------------------------------
// OpenAI Codex / ChatGPT
// ---------------------------------------------------------------------------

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

async fn login_openai_codex(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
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

async fn refresh_codex(base: &Credential) -> Result<Credential> {
    refresh_codex_at(base, CODEX_TOKEN_URL).await
}

async fn refresh_codex_at(base: &Credential, token_url: &str) -> Result<Credential> {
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

// ---------------------------------------------------------------------------
// Google AI Ultra (OAuth + DPoP) and Google API keys
// ---------------------------------------------------------------------------

fn google_client_credentials(existing: Option<&Credential>) -> Result<(String, String)> {
    if let Some(Credential::Oauth { extra, .. }) = existing
        && let (Some(id), Some(secret)) = (
            extra.get("googleClientId").and_then(Value::as_str),
            extra.get("googleClientSecret").and_then(Value::as_str),
        )
        && !id.is_empty()
        && !secret.is_empty()
    {
        return Ok((id.to_string(), secret.to_string()));
    }
    let id = env::var("HILO_GOOGLE_CLIENT_ID")
        .or_else(|_| env::var("GOOGLE_CLIENT_ID"))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let secret = env::var("HILO_GOOGLE_CLIENT_SECRET")
        .or_else(|_| env::var("GOOGLE_CLIENT_SECRET"))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    match (id, secret) {
        (Some(id), Some(secret)) => Ok((id, secret)),
        _ => Err(HiloError::Auth(
            "Google AI Ultra sign-in requires a Google Desktop OAuth client approved for the \
             AI Ultra plan. Set HILO_GOOGLE_CLIENT_ID and HILO_GOOGLE_CLIENT_SECRET, or log in \
             with a Gemini API key instead."
                .to_string(),
        )),
    }
}

fn create_dpop_key() -> Result<Value> {
    let signing_key = loop {
        let bytes = oauth::random_bytes(32)?;
        if let Ok(key) = SigningKey::from_slice(&bytes) {
            break key;
        }
    };
    let verifying = signing_key.verifying_key();
    let point = verifying.to_encoded_point(false);
    let x = point
        .x()
        .map(|x| oauth::base64url(x.as_slice()))
        .ok_or_else(|| HiloError::Auth("cannot encode DPoP public key".to_string()))?;
    let y = point
        .y()
        .map(|y| oauth::base64url(y.as_slice()))
        .ok_or_else(|| HiloError::Auth("cannot encode DPoP public key".to_string()))?;
    let d = oauth::base64url(signing_key.to_bytes().as_slice());
    Ok(json!({
        "kty": "EC",
        "crv": "P-256",
        "x": x,
        "y": y,
        "d": d,
    }))
}

fn sign_dpop_proof(
    key: &Value,
    jti: &str,
    nonce: Option<&str>,
    iat: Option<i64>,
) -> Result<String> {
    sign_dpop_proof_for(key, jti, nonce, iat, GOOGLE_TOKEN_URL)
}

fn sign_dpop_proof_for(
    key: &Value,
    jti: &str,
    nonce: Option<&str>,
    iat: Option<i64>,
    htu: &str,
) -> Result<String> {
    let field = |name: &str| -> Result<String> {
        key.get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| HiloError::Auth("Stored Google DPoP key is invalid".to_string()))
    };
    let kty = field("kty")?;
    let crv = field("crv")?;
    let x = field("x")?;
    let y = field("y")?;
    let d = field("d")?;
    let d_bytes = URL_SAFE_NO_PAD
        .decode(d)
        .map_err(|_| HiloError::Auth("Stored Google DPoP key is invalid".to_string()))?;
    let signing_key = SigningKey::from_slice(&d_bytes)
        .map_err(|_| HiloError::Auth("Stored Google DPoP key is invalid".to_string()))?;
    let header = json!({
        "typ": "dpop+jwt",
        "alg": "ES256",
        "jwk": { "kty": kty, "crv": crv, "x": x, "y": y },
    });
    let mut payload = Map::new();
    payload.insert("jti".to_string(), Value::String(jti.to_string()));
    if let Some(nonce) = nonce {
        payload.insert("nonce".to_string(), Value::String(nonce.to_string()));
    }
    payload.insert("htm".to_string(), Value::String("POST".to_string()));
    payload.insert("htu".to_string(), Value::String(htu.to_string()));
    payload.insert(
        "iat".to_string(),
        Value::Number(iat.unwrap_or_else(|| chrono::Utc::now().timestamp()).into()),
    );
    let header = oauth::base64url(serde_json::to_string(&header)?.as_bytes());
    let payload = oauth::base64url(serde_json::to_string(&payload)?.as_bytes());
    let signing_input = format!("{header}.{payload}");
    let signature: Signature = signing_key.sign(signing_input.as_bytes());
    let signature = oauth::base64url(signature.to_bytes().as_slice());
    Ok(format!("{signing_input}.{signature}"))
}

fn check_google_id_token(id_token: Option<&str>, nonce: &str, client_id: &str) -> Result<()> {
    let token = id_token
        .ok_or_else(|| HiloError::Auth("Google sign-in returned no ID token".to_string()))?;
    let claims = oauth::decode_jwt_payload(token).ok_or_else(|| {
        HiloError::Auth("Google sign-in returned an invalid ID token".to_string())
    })?;
    let issuer = claims
        .get("iss")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let issuer_ok = issuer == "https://accounts.google.com" || issuer == "accounts.google.com";
    let audience_ok = match claims.get("aud") {
        Some(Value::String(audience)) => audience == client_id,
        Some(Value::Array(audiences)) => audiences
            .iter()
            .any(|audience| audience.as_str() == Some(client_id)),
        _ => false,
    };
    let nonce_ok = claims.get("nonce").and_then(Value::as_str) == Some(nonce);
    let expires = claims.get("exp").and_then(Value::as_i64).unwrap_or(0);
    let not_expired = expires.saturating_mul(1000) > (oauth::now_ms() as i64) - 60_000;
    if !issuer_ok || !audience_ok || !nonce_ok || !not_expired {
        return Err(HiloError::Auth(
            "Google sign-in returned an ID token that failed validation".to_string(),
        ));
    }
    Ok(())
}

struct GoogleTokenHttp {
    status: u16,
    body: Value,
    nonce: Option<String>,
    server_time: Option<i64>,
}

async fn post_google_token(
    client: &Client,
    client_id: &str,
    client_secret: &str,
    params: &[(&str, &str)],
    dpop: &str,
) -> Result<GoogleTokenHttp> {
    post_google_token_at(
        client,
        GOOGLE_TOKEN_URL,
        client_id,
        client_secret,
        params,
        dpop,
    )
    .await
}

async fn post_google_token_at(
    client: &Client,
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    params: &[(&str, &str)],
    dpop: &str,
) -> Result<GoogleTokenHttp> {
    let mut form: Vec<(&str, &str)> = params.to_vec();
    form.push(("client_id", client_id));
    form.push(("client_secret", client_secret));
    let response = send(
        client
            .post(token_url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json")
            .header("DPoP", dpop)
            .form(&form),
        "Google token request",
    )
    .await?;
    let nonce = response
        .headers()
        .get("dpop-nonce")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let server_time = response
        .headers()
        .get("date")
        .and_then(|value| value.to_str().ok())
        .and_then(|date| chrono::DateTime::parse_from_rfc2822(date).ok())
        .map(|date| date.timestamp());
    let response = read_response(response).await?;
    Ok(GoogleTokenHttp {
        status: response.status,
        body: response.body,
        nonce,
        server_time,
    })
}

async fn login_google(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
    let (client_id, client_secret) = google_client_credentials(None)?;
    let pkce = oauth::generate_pkce()?;
    let state = oauth::random_token(32)?;
    let nonce = oauth::random_token(32)?;
    let dpop_key = create_dpop_key()?;
    let callback =
        oauth::LoopbackCallback::bind("127.0.0.1", 0, "/oauth2callback", "127.0.0.1", Some(&state))
            .await?;
    let redirect_uri = callback.redirect_uri.clone();
    let query = oauth::build_query(&[
        ("client_id", &client_id),
        ("redirect_uri", &redirect_uri),
        ("response_type", "code"),
        ("scope", GOOGLE_SCOPES),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
        ("state", &state),
        ("nonce", &nonce),
    ]);
    let url = format!("{GOOGLE_AUTHORIZE_URL}?{query}");
    oauth::present_url(interaction, url, None);
    interaction.notify(AuthEvent::Info(
        "Requests on the Google AI Ultra plan follow Google's Unpaid Services terms: Google may log and review prompts and responses. https://ai.google.dev/gemini-api/terms#unpaid-services"
            .to_string(),
    ));
    let input = oauth::wait_for_code(
        interaction,
        Some(callback),
        "Continue with Google in your browser. If the browser is on another machine, paste the final URL from its address bar here:",
        &redirect_uri,
        oauth::DEFAULT_LOGIN_TIMEOUT,
    )
    .await?;
    let code = match input {
        oauth::OAuthInput::Callback(code) => code,
        oauth::OAuthInput::Manual(raw) => {
            let parsed = oauth::parse_authorization_input(&raw);
            if let Some(error) = raw
                .split_once("error=")
                .and_then(|(_, rest)| rest.split('&').next())
                .map(oauth::url_decode)
            {
                if error == "access_denied" {
                    return Err(HiloError::Auth("Sign-in was canceled".to_string()));
                }
                return Err(HiloError::Auth(format!("Google sign-in failed: {error}")));
            }
            if let Some(actual) = &parsed.state
                && actual != &state
            {
                return Err(HiloError::Auth("Sign-in state mismatch".to_string()));
            }
            parsed
                .code
                .ok_or_else(|| HiloError::Auth("Missing authorization code".to_string()))?
        }
    };
    interaction.notify(AuthEvent::Progress("Finishing sign-in...".to_string()));
    // The code-exchange DPoP proof uses the code hash as jti.
    let jti = oauth::base64url(Sha256::digest(code.as_bytes()).as_slice());
    let proof = sign_dpop_proof(&dpop_key, &jti, None, None)?;
    let client = http_client()?;
    let token = post_google_token(
        &client,
        &client_id,
        &client_secret,
        &[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("code_verifier", pkce.verifier.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
        ],
        &proof,
    )
    .await?;
    if token.status != 200
        || body_string(&token.body, "access_token").is_none()
        || body_string(&token.body, "refresh_token").is_none()
    {
        let detail =
            error_detail(&token.body).unwrap_or_else(|| "token exchange failed".to_string());
        return Err(HiloError::Auth(format!(
            "Google sign-in failed: {} {detail}",
            token.status
        )));
    }
    let access = body_string(&token.body, "access_token").unwrap();
    let refresh = body_string(&token.body, "refresh_token").unwrap();
    let granted_scope = body_string(&token.body, "scope").unwrap_or_default();
    if !granted_scope
        .split(' ')
        .any(|scope| scope == GOOGLE_QUOTA_SCOPE)
    {
        return Err(HiloError::Auth(
            "Google did not grant access to the Google AI Ultra plan. Try signing in again."
                .to_string(),
        ));
    }
    check_google_id_token(
        body_string(&token.body, "id_token").as_deref(),
        &nonce,
        &client_id,
    )?;
    let expires_in = body_u64(&token.body, "expires_in").unwrap_or(3599);
    let mut credential = oauth_credential(access, refresh, oauth::expires_ms(expires_in, 0));
    if let Credential::Oauth { extra, .. } = &mut credential {
        extra.insert("dpopKey".to_string(), dpop_key);
        extra.insert("googleClientId".to_string(), Value::String(client_id));
        extra.insert(
            "googleClientSecret".to_string(),
            Value::String(client_secret),
        );
    }
    Ok(credential)
}

async fn refresh_google(base: &Credential) -> Result<Credential> {
    refresh_google_at(base, GOOGLE_TOKEN_URL).await
}

async fn refresh_google_at(base: &Credential, token_url: &str) -> Result<Credential> {
    let Credential::Oauth { refresh, extra, .. } = base else {
        return Err(HiloError::Auth(
            "Google credential is not OAuth".to_string(),
        ));
    };
    let (client_id, client_secret) = google_client_credentials(Some(base))?;
    let dpop_key = extra
        .get("dpopKey")
        .cloned()
        .ok_or_else(|| HiloError::Auth("Stored Google DPoP key is missing".to_string()))?;
    let stored_nonce = extra
        .get("dpopNonce")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut nonce = stored_nonce;
    let mut iat: Option<i64> = None;
    let client = http_client()?;
    let mut result = {
        let jti = oauth::random_token(24)?;
        let proof = sign_dpop_proof_for(&dpop_key, &jti, nonce.as_deref(), iat, token_url)?;
        post_google_token_at(
            &client,
            token_url,
            &client_id,
            &client_secret,
            &[("grant_type", "refresh_token"), ("refresh_token", refresh)],
            &proof,
        )
        .await?
    };
    for _ in 0..2 {
        let error = result.body.get("error").and_then(Value::as_str);
        if error == Some("use_dpop_nonce") {
            if let Some(new_nonce) = result.nonce.clone()
                && Some(&new_nonce) != nonce.as_ref()
            {
                nonce = Some(new_nonce);
            } else {
                break;
            }
        } else if error == Some("invalid_dpop_proof") && iat.is_none() {
            if let Some(server_time) = result.server_time {
                iat = Some(server_time);
            } else {
                break;
            }
        } else {
            break;
        }
        let jti = oauth::random_token(24)?;
        let proof = sign_dpop_proof_for(&dpop_key, &jti, nonce.as_deref(), iat, token_url)?;
        result = post_google_token_at(
            &client,
            token_url,
            &client_id,
            &client_secret,
            &[("grant_type", "refresh_token"), ("refresh_token", refresh)],
            &proof,
        )
        .await?;
    }
    let error = result.body.get("error").and_then(Value::as_str);
    if result.status != 200 || body_string(&result.body, "access_token").is_none() {
        if matches!(error, Some("invalid_grant") | Some("unauthorized_client")) {
            return Err(HiloError::Auth(
                "Your Google AI Ultra plan sign-in is no longer valid. Run /login to sign in again."
                    .to_string(),
            ));
        }
        let detail =
            error_detail(&result.body).unwrap_or_else(|| "token refresh failed".to_string());
        return Err(HiloError::Auth(format!(
            "Google token refresh failed: {} {detail}",
            result.status
        )));
    }
    let access = body_string(&result.body, "access_token").unwrap();
    let expires_in = body_u64(&result.body, "expires_in").unwrap_or(3599);
    let latest_nonce = result.nonce.clone().or(nonce);
    let mut fresh = refresh_oauth(
        base,
        access,
        body_string(&result.body, "refresh_token"),
        oauth::expires_ms(expires_in, 0),
        None,
    );
    if let Credential::Oauth { extra, .. } = &mut fresh {
        if let Some(nonce) = latest_nonce {
            extra.insert("dpopNonce".to_string(), Value::String(nonce));
        }
        extra.insert("dpopKey".to_string(), dpop_key);
        extra.insert("googleClientId".to_string(), Value::String(client_id));
        extra.insert(
            "googleClientSecret".to_string(),
            Value::String(client_secret),
        );
    }
    Ok(fresh)
}

// ---------------------------------------------------------------------------
// Refresh dispatch
// ---------------------------------------------------------------------------

pub async fn refresh_credential(provider: &str, credential: Credential) -> Result<Credential> {
    match provider {
        "anthropic" => refresh_anthropic(&credential).await,
        "openrouter" => Ok(credential),
        "github-copilot" => refresh_copilot(&credential).await,
        "openai-codex" => refresh_codex(&credential).await,
        "google" => refresh_google(&credential).await,
        other => Err(HiloError::Auth(format!(
            "provider '{other}' does not support OAuth token refresh"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::task::JoinHandle;

    type MockResponse = (u16, Vec<(&'static str, &'static str)>, String);

    async fn serve_sequence(responses: Vec<MockResponse>) -> (String, JoinHandle<Vec<String>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let mut requests = Vec::new();
            for (status, headers, body) in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 2048];
                loop {
                    let read = socket.read(&mut chunk).await.unwrap();
                    if read == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..read]);
                    let Some(head) = buf
                        .windows(4)
                        .position(|window| window == b"\r\n\r\n")
                        .map(|pos| pos + 4)
                    else {
                        continue;
                    };
                    let headers = String::from_utf8_lossy(&buf[..head]).to_ascii_lowercase();
                    let length = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buf.len() >= head + length {
                        break;
                    }
                }
                requests.push(String::from_utf8_lossy(&buf).to_string());
                let reason = match status {
                    200 => "OK",
                    400 => "Bad Request",
                    401 => "Unauthorized",
                    _ => "Error",
                };
                let mut extra = String::new();
                for (name, value) in headers {
                    extra.push_str(&format!("{name}: {value}\r\n"));
                }
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
            requests
        });
        (format!("http://{addr}"), handle)
    }

    fn header_value(request: &str, name: &str) -> Option<String> {
        request.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        })
    }

    fn dpop_claims(request: &str) -> Value {
        let proof = header_value(request, "dpop").expect("DPoP header");
        let payload = proof.split('.').nth(1).expect("DPoP payload");
        let bytes = URL_SAFE_NO_PAD.decode(payload).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn codex_jwt(account_id: &str) -> String {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#);
        let payload = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&json!({
                "https://api.openai.com/auth": { "chatgpt_account_id": account_id }
            }))
            .unwrap(),
        );
        format!("{header}.{payload}.signature")
    }

    fn google_credential() -> Credential {
        let mut extra = BTreeMap::new();
        extra.insert("dpopKey".to_string(), create_dpop_key().unwrap());
        extra.insert(
            "googleClientId".to_string(),
            Value::String("google-client".to_string()),
        );
        extra.insert(
            "googleClientSecret".to_string(),
            Value::String("google-secret".to_string()),
        );
        extra.insert(
            "dpopNonce".to_string(),
            Value::String("stored-nonce".to_string()),
        );
        Credential::Oauth {
            access: "old-google-access".to_string(),
            refresh: "google-refresh".to_string(),
            expires: 0,
            account_id: None,
            enterprise_url: None,
            extra,
        }
    }

    #[tokio::test]
    async fn refreshes_anthropic_token_and_rotates_refresh_token() {
        let (base_url, server) = serve_sequence(vec![(
            200,
            vec![],
            json!({
                "access_token": "new-access",
                "refresh_token": "new-refresh",
                "expires_in": 3600
            })
            .to_string(),
        )])
        .await;
        let base = Credential::oauth("old-access", "old-refresh", 0);
        let fresh = refresh_anthropic_at(&base, &format!("{base_url}/v1/oauth/token"))
            .await
            .unwrap();
        match fresh {
            Credential::Oauth {
                access,
                refresh,
                expires,
                ..
            } => {
                assert_eq!(access, "new-access");
                assert_eq!(refresh, "new-refresh");
                assert!(expires > oauth::now_ms());
            }
            other => panic!("unexpected credential: {other:?}"),
        }
        let request = server.await.unwrap().remove(0);
        assert!(request.starts_with("POST /v1/oauth/token HTTP/1.1"));
        assert!(request.contains("\"grant_type\":\"refresh_token\""));
        assert!(request.contains("\"refresh_token\":\"old-refresh\""));
        assert!(request.contains(ANTHROPIC_CLIENT_ID));
    }

    #[tokio::test]
    async fn anthropic_refresh_keeps_old_refresh_token_when_omitted() {
        let (base_url, server) = serve_sequence(vec![(
            200,
            vec![],
            json!({ "access_token": "new-access", "expires_in": 60 }).to_string(),
        )])
        .await;
        let base = Credential::oauth("old-access", "keep-refresh", 0);
        let fresh = refresh_anthropic_at(&base, &format!("{base_url}/v1/oauth/token"))
            .await
            .unwrap();
        let Credential::Oauth { refresh, .. } = fresh else {
            panic!("expected oauth credential");
        };
        assert_eq!(refresh, "keep-refresh");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn refreshes_codex_token_and_extracts_account_id() {
        let access = codex_jwt("acct_new");
        let (base_url, server) = serve_sequence(vec![(
            200,
            vec![],
            json!({
                "access_token": access,
                "refresh_token": "codex-refresh-2",
                "expires_in": 3600
            })
            .to_string(),
        )])
        .await;
        let base = Credential::oauth("old", "codex-refresh-1", 0);
        let fresh = refresh_codex_at(&base, &format!("{base_url}/oauth/token"))
            .await
            .unwrap();
        match fresh {
            Credential::Oauth {
                access,
                refresh,
                account_id,
                ..
            } => {
                assert_eq!(access, codex_jwt("acct_new"));
                assert_eq!(refresh, "codex-refresh-2");
                assert_eq!(account_id.as_deref(), Some("acct_new"));
            }
            other => panic!("unexpected credential: {other:?}"),
        }
        let request = server.await.unwrap().remove(0);
        assert!(request.starts_with("POST /oauth/token HTTP/1.1"));
        assert!(request.contains("grant_type=refresh_token"));
        assert!(request.contains("refresh_token=codex-refresh-1"));
        assert!(request.contains(CODEX_CLIENT_ID));
    }

    #[tokio::test]
    async fn refreshes_copilot_token_and_preserves_unrelated_extras() {
        let (base_url, server) = serve_sequence(vec![(
            200,
            vec![],
            json!({ "token": "copilot-access-2", "expires_at": 2_000_000_000u64 }).to_string(),
        )])
        .await;
        let mut extra = BTreeMap::new();
        extra.insert("accountId".to_string(), Value::String("stale".to_string()));
        extra.insert(
            "modelList".to_string(),
            json!([{ "id": "claude-sonnet-4" }]),
        );
        let base = Credential::Oauth {
            access: "copilot-access-1".to_string(),
            refresh: "github-token".to_string(),
            expires: 0,
            account_id: Some("acct".to_string()),
            enterprise_url: None,
            extra,
        };
        let fresh = refresh_copilot_at(&base, &format!("{base_url}/copilot_internal/v2/token"))
            .await
            .unwrap();
        match fresh {
            Credential::Oauth {
                access,
                refresh,
                expires,
                extra,
                ..
            } => {
                assert_eq!(access, "copilot-access-2");
                assert_eq!(refresh, "github-token");
                assert_eq!(expires, 2_000_000_000 * 1000 - 5 * 60 * 1000);
                assert!(!extra.contains_key("accountId"));
                assert_eq!(
                    extra.get("modelList").unwrap(),
                    &json!([{ "id": "claude-sonnet-4" }])
                );
            }
            other => panic!("unexpected credential: {other:?}"),
        }
        let request = server.await.unwrap().remove(0);
        assert!(request.starts_with("GET /copilot_internal/v2/token HTTP/1.1"));
        assert_eq!(
            header_value(&request, "authorization").as_deref(),
            Some("Bearer github-token")
        );
        assert_eq!(
            header_value(&request, "user-agent").as_deref(),
            Some(COPILOT_USER_AGENT)
        );
    }

    #[tokio::test]
    async fn google_refresh_retries_with_dpop_nonce_and_server_time() {
        let (base_url, server) = serve_sequence(vec![
            (
                400,
                vec![("dpop-nonce", "nonce-1")],
                json!({ "error": "use_dpop_nonce" }).to_string(),
            ),
            (
                400,
                vec![("date", "Wed, 16 Dec 2026 00:00:00 GMT")],
                json!({ "error": "invalid_dpop_proof" }).to_string(),
            ),
            (
                200,
                vec![("dpop-nonce", "nonce-2")],
                json!({ "access_token": "google-access-2", "expires_in": 3599 }).to_string(),
            ),
        ])
        .await;
        let token_url = format!("{base_url}/token");
        let fresh = refresh_google_at(&google_credential(), &token_url)
            .await
            .unwrap();
        let server_time = chrono::DateTime::parse_from_rfc2822("Wed, 16 Dec 2026 00:00:00 GMT")
            .unwrap()
            .timestamp();
        match fresh {
            Credential::Oauth {
                access,
                refresh,
                extra,
                ..
            } => {
                assert_eq!(access, "google-access-2");
                assert_eq!(refresh, "google-refresh");
                assert_eq!(
                    extra.get("dpopNonce").and_then(Value::as_str),
                    Some("nonce-2")
                );
                assert!(extra.contains_key("dpopKey"));
                assert_eq!(
                    extra.get("googleClientId").and_then(Value::as_str),
                    Some("google-client")
                );
                assert_eq!(
                    extra.get("googleClientSecret").and_then(Value::as_str),
                    Some("google-secret")
                );
            }
            other => panic!("unexpected credential: {other:?}"),
        }

        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 3);
        let first = dpop_claims(&requests[0]);
        assert_eq!(
            first.get("nonce").and_then(Value::as_str),
            Some("stored-nonce")
        );
        assert_eq!(
            first.get("htu").and_then(Value::as_str),
            Some(token_url.as_str())
        );
        assert_eq!(first.get("htm").and_then(Value::as_str), Some("POST"));
        assert!(first.get("jti").and_then(Value::as_str).is_some());
        let second = dpop_claims(&requests[1]);
        assert_eq!(second.get("nonce").and_then(Value::as_str), Some("nonce-1"));
        let third = dpop_claims(&requests[2]);
        assert_eq!(third.get("nonce").and_then(Value::as_str), Some("nonce-1"));
        assert_eq!(third.get("iat").and_then(Value::as_i64), Some(server_time));
        for request in &requests {
            assert!(request.contains("grant_type=refresh_token"));
            assert!(request.contains("refresh_token=google-refresh"));
            assert!(request.contains("client_id=google-client"));
            assert!(request.contains("client_secret=google-secret"));
        }
    }

    #[tokio::test]
    async fn google_refresh_reports_invalid_grant_as_sign_in_again() {
        let (base_url, server) = serve_sequence(vec![(
            400,
            vec![],
            json!({ "error": "invalid_grant" }).to_string(),
        )])
        .await;
        let error = refresh_google_at(&google_credential(), &format!("{base_url}/token"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no longer valid"), "{error}");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn refresh_dispatch_rejects_unknown_and_api_key_credentials() {
        let api_key = Credential::api_key("sk-test");
        let error = refresh_credential("nope", api_key.clone())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("does not support OAuth"));
        let error = refresh_credential("anthropic", api_key.clone())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("not OAuth"));
        let unchanged = refresh_credential("openrouter", api_key.clone())
            .await
            .unwrap();
        assert_eq!(unchanged, api_key);
    }

    #[test]
    fn validates_google_id_token_claims() {
        let nonce = "expected-nonce";
        let client_id = "client-id";
        let encode = |claims: Value| {
            let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#);
            let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap());
            format!("{header}.{payload}.signature")
        };
        let good = json!({
            "iss": "https://accounts.google.com",
            "aud": client_id,
            "nonce": nonce,
            "exp": (oauth::now_ms() / 1000 + 600) as i64,
        });
        assert!(check_google_id_token(Some(&encode(good.clone())), nonce, client_id).is_ok());
        assert!(check_google_id_token(None, nonce, client_id).is_err());
        let mut wrong_nonce = good.clone();
        wrong_nonce["nonce"] = json!("other");
        assert!(check_google_id_token(Some(&encode(wrong_nonce)), nonce, client_id).is_err());
        let mut wrong_aud = good.clone();
        wrong_aud["aud"] = json!("other-client");
        assert!(check_google_id_token(Some(&encode(wrong_aud)), nonce, client_id).is_err());
        let mut expired = good;
        expired["exp"] = json!(1);
        assert!(check_google_id_token(Some(&encode(expired)), nonce, client_id).is_err());
    }
}
