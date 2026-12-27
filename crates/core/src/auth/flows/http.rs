//! Shared HTTP request helpers for provider token endpoints.

use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};

use crate::error::{HiloError, Result};

use super::super::{Credential, oauth};

pub(super) fn http_client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(oauth::DEFAULT_TOKEN_TIMEOUT)
        .build()?)
}

pub(super) struct HttpResponse {
    pub(super) status: u16,
    pub(super) body: Value,
    raw: String,
}

pub(super) async fn send(request: RequestBuilder, context: &str) -> Result<reqwest::Response> {
    request
        .send()
        .await
        .map_err(|error| HiloError::Auth(format!("{context} request failed: {error}")))
}

pub(super) async fn read_response(response: reqwest::Response) -> Result<HttpResponse> {
    let status = response.status().as_u16();
    let raw = response.text().await?;
    let body = serde_json::from_str(&raw).unwrap_or_else(|_| json!({ "raw": raw.clone() }));
    Ok(HttpResponse { status, body, raw })
}

pub(super) fn error_detail(body: &Value) -> Option<String> {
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

pub(super) fn response_error(context: &str, response: &HttpResponse) -> HiloError {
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

pub(super) fn body_string(body: &Value, key: &str) -> Option<String> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(super) fn body_u64(body: &Value, key: &str) -> Option<u64> {
    body.get(key).and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

pub(super) fn oauth_credential(
    access: impl Into<String>,
    refresh: impl Into<String>,
    expires: u64,
) -> Credential {
    Credential::oauth(access, refresh, expires)
}

pub(super) fn refresh_oauth(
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
