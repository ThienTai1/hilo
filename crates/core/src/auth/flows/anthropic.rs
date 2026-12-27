//! Anthropic Claude Pro/Max OAuth login and refresh.

use serde_json::json;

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
    ANTHROPIC_AUTHORIZE_URL, ANTHROPIC_CLIENT_ID, ANTHROPIC_COPY_CODE_REDIRECT_URI,
    ANTHROPIC_REDIRECT_URI, ANTHROPIC_SCOPES, ANTHROPIC_TOKEN_URL,
};

pub(super) async fn login_anthropic(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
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

pub(super) async fn refresh_anthropic(base: &Credential) -> Result<Credential> {
    refresh_anthropic_at(base, ANTHROPIC_TOKEN_URL).await
}

pub(super) async fn refresh_anthropic_at(base: &Credential, token_url: &str) -> Result<Credential> {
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
