//! Google AI Ultra OAuth with DPoP, ID-token validation, and refresh.

use std::env;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use reqwest::Client;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::error::{HiloError, Result};

use super::super::{
    Credential,
    interaction::{AuthEvent, AuthInteraction},
    oauth,
};
use super::http::{
    body_string, body_u64, error_detail, http_client, oauth_credential, read_response,
    refresh_oauth, send,
};
use super::{GOOGLE_AUTHORIZE_URL, GOOGLE_QUOTA_SCOPE, GOOGLE_SCOPES, GOOGLE_TOKEN_URL};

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

pub(super) fn create_dpop_key() -> Result<Value> {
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

pub(super) fn check_google_id_token(
    id_token: Option<&str>,
    nonce: &str,
    client_id: &str,
) -> Result<()> {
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

pub(super) async fn login_google(interaction: &mut dyn AuthInteraction) -> Result<Credential> {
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

pub(super) async fn refresh_google(base: &Credential) -> Result<Credential> {
    refresh_google_at(base, GOOGLE_TOKEN_URL).await
}

pub(super) async fn refresh_google_at(base: &Credential, token_url: &str) -> Result<Credential> {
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
