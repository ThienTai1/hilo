//! OpenRouter OAuth PKCE login.

use serde_json::json;

use crate::error::{HiloError, Result};

use super::super::{
    Credential,
    interaction::{AuthEvent, AuthInteraction},
    oauth,
};
use super::http::{
    body_string, http_client, oauth_credential, read_response, response_error, send,
};
use super::{OPENROUTER_AUTHORIZE_URL, OPENROUTER_FAR_FUTURE_EXPIRY, OPENROUTER_TOKEN_URL};

pub(super) async fn login_openrouter(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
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
