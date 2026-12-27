//! Token refresh and validation tests using local mock HTTP servers.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::JoinHandle;

use super::super::{Credential, oauth};
use super::anthropic::refresh_anthropic_at;
use super::codex::refresh_codex_at;
use super::copilot::refresh_copilot_at;
use super::google::{check_google_id_token, create_dpop_key, refresh_google_at};
use super::*;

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
