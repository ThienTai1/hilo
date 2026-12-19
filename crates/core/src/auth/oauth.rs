//! OAuth/PKCE helpers shared by provider login and refresh flows.

use std::{
    fs::File,
    io::Read,
    process::{Command, Stdio},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout},
};

use crate::error::{HiloError, Result};

use super::interaction::{AuthEvent, AuthInteraction, AuthPrompt};

pub const DEFAULT_LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const DEFAULT_TOKEN_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

pub fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

pub fn expires_ms(expires_in_secs: u64, skew_secs: u64) -> u64 {
    now_ms()
        .saturating_add(expires_in_secs.saturating_mul(1000))
        .saturating_sub(skew_secs.saturating_mul(1000))
}

pub fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn random_bytes(len: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0u8; len];
    match File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes)) {
        Ok(()) => Ok(bytes),
        Err(_) => {
            // Portable fallback with enough entropy for loopback OAuth state/PKCE.
            let mut out = Vec::with_capacity(len);
            while out.len() < len {
                out.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
            }
            out.truncate(len);
            Ok(out)
        }
    }
}

pub fn random_token(bytes: usize) -> Result<String> {
    Ok(base64url(&random_bytes(bytes)?))
}

pub fn random_hex(bytes: usize) -> Result<String> {
    Ok(random_bytes(bytes)?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub fn generate_pkce() -> Result<Pkce> {
    let verifier = random_token(32)?;
    let challenge = base64url(Sha256::digest(verifier.as_bytes()).as_slice());
    Ok(Pkce {
        verifier,
        challenge,
    })
}

/// Percent-encode a query component (RFC 3986 unreserved characters stay).
pub fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn url_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    out.push(byte);
                    i += 3;
                    continue;
                }
                out.push(b'%');
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn build_query(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{}={}", url_encode(key), url_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((key, value)) => (url_decode(key), url_decode(value)),
            None => (url_decode(pair), String::new()),
        })
        .collect()
}

pub fn query_value(query: &str, key: &str) -> Option<String> {
    parse_query(query)
        .into_iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
        .filter(|value| !value.is_empty())
}

/// Parse the many shapes a user may paste: a full redirect URL, `code#state`,
/// a query string, or a bare code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedAuthInput {
    pub code: Option<String>,
    pub state: Option<String>,
}

pub fn parse_authorization_input(input: &str) -> ParsedAuthInput {
    let value = input.trim();
    if value.is_empty() {
        return ParsedAuthInput::default();
    }

    if let Some((_, rest)) = value.split_once('?') {
        let query = rest.split('#').next().unwrap_or(rest);
        let parsed = ParsedAuthInput {
            code: query_value(query, "code"),
            state: query_value(query, "state"),
        };
        if parsed.code.is_some() {
            return parsed;
        }
    }

    if value.contains("://") || value.starts_with("localhost") || value.starts_with("127.0.0.1") {
        let query = value.split_once('?').map(|(_, rest)| rest).unwrap_or("");
        let query = query.split('#').next().unwrap_or(query);
        return ParsedAuthInput {
            code: query_value(query, "code"),
            state: query_value(query, "state"),
        };
    }

    if let Some((code, state)) = value.split_once('#') {
        return ParsedAuthInput {
            code: Some(url_decode(code)).filter(|code| !code.is_empty()),
            state: Some(url_decode(state)).filter(|state| !state.is_empty()),
        };
    }

    if value.contains("code=") {
        return ParsedAuthInput {
            code: query_value(value, "code"),
            state: query_value(value, "state"),
        };
    }

    ParsedAuthInput {
        code: Some(value.to_string()),
        state: None,
    }
}

/// Extract the payload of a JWT without verifying its signature. Safe here
/// because the token came directly from the provider's TLS token endpoint.
pub fn decode_jwt_payload(token: &str) -> Option<serde_json::Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn open_browser(url: &str) {
    let mut result = if let Ok(browser) = std::env::var("BROWSER") {
        let mut parts = browser.split_whitespace();
        match parts.next() {
            Some(program) => {
                let mut command = Command::new(program);
                command.args(parts).arg(url);
                command
            }
            None => return,
        }
    } else if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg(url);
        command
    } else if cfg!(target_os = "windows") {
        let mut command = Command::new("cmd");
        command.args(["/C", "start", "", url]);
        command
    } else {
        let mut command = Command::new("xdg-open");
        command.arg(url);
        command
    };
    let _ = result
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn present_url(interaction: &mut dyn AuthInteraction, url: String, instructions: Option<&str>) {
    interaction.notify(AuthEvent::Url {
        url: url.clone(),
        instructions: instructions.map(str::to_string),
    });
    if interaction.allow_browser() {
        open_browser(&url);
    }
}

pub fn present_device_code(
    interaction: &mut dyn AuthInteraction,
    user_code: String,
    verification_uri: String,
    interval_seconds: Option<u64>,
    expires_in_seconds: Option<u64>,
) {
    interaction.notify(AuthEvent::DeviceCode {
        user_code,
        verification_uri: verification_uri.clone(),
        interval_seconds,
        expires_in_seconds,
    });
    if interaction.allow_browser() {
        open_browser(&verification_uri);
    }
}

/// A one-shot loopback HTTP listener for OAuth redirects.
pub struct LoopbackCallback {
    listener: TcpListener,
    pub redirect_uri: String,
    path: String,
    state: Option<String>,
}

impl LoopbackCallback {
    pub async fn bind(
        host: &str,
        port: u16,
        path: &str,
        redirect_host: &str,
        state: Option<&str>,
    ) -> Result<Self> {
        let listener = TcpListener::bind((host, port)).await.map_err(|error| {
            HiloError::Auth(format!(
                "cannot listen for OAuth callback on {host}:{port}: {error}"
            ))
        })?;
        let actual_port = listener.local_addr()?.port();
        let path = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        Ok(Self {
            listener,
            redirect_uri: format!("http://{redirect_host}:{actual_port}{path}"),
            path,
            state: state.map(str::to_string),
        })
    }

    pub fn port(&self) -> Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    /// Wait for one matching redirect and return the authorization code.
    pub async fn wait(self) -> Result<String> {
        loop {
            let (mut socket, _) = self.listener.accept().await?;
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 2048];
            loop {
                let read = match timeout(Duration::from_secs(5), socket.read(&mut chunk)).await {
                    Ok(Ok(0)) | Err(_) => break,
                    Ok(Ok(read)) => read,
                    Ok(Err(_)) => break,
                };
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") || buffer.len() > 16_384 {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&buffer);
            let request_line = request.lines().next().unwrap_or_default();
            let target = request_line.split_whitespace().nth(1).unwrap_or_default();
            let (request_path, query) = target.split_once('?').unwrap_or((target, ""));

            if request_path != self.path {
                let _ = write_http(&mut socket, 404, "Not found", "Not found").await;
                continue;
            }

            if let Some(error) = query_value(query, "error") {
                let detail = query_value(query, "error_description")
                    .map(|description| format!(": {description}"))
                    .unwrap_or_default();
                let _ = write_http(
                    &mut socket,
                    400,
                    "Sign-in failed",
                    "Sign-in failed. You can close this window and return to Hilo.",
                )
                .await;
                return Err(HiloError::Auth(format!(
                    "OAuth sign-in failed: {error}{detail}"
                )));
            }

            if let (Some(expected), Some(actual)) = (&self.state, query_value(query, "state"))
                && expected != &actual
            {
                let _ = write_http(
                    &mut socket,
                    400,
                    "State mismatch",
                    "OAuth state mismatch. You can close this window and return to Hilo.",
                )
                .await;
                return Err(HiloError::Auth("OAuth state mismatch".to_string()));
            }

            let Some(code) = query_value(query, "code") else {
                let _ = write_http(
                    &mut socket,
                    400,
                    "Missing code",
                    "The callback carried no authorization code.",
                )
                .await;
                return Err(HiloError::Auth(
                    "OAuth callback carried no authorization code".to_string(),
                ));
            };

            let _ = write_http(
                &mut socket,
                200,
                "Signed in",
                "Signed in. You can close this window and return to Hilo.",
            )
            .await;
            return Ok(code);
        }
    }
}

async fn write_http(
    socket: &mut tokio::net::TcpStream,
    status: u16,
    title: &str,
    message: &str,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title></head>\
         <body style=\"font-family: sans-serif; padding: 2rem;\"><h1>{title}</h1><p>{message}</p></body></html>"
    );
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: text/html; charset=utf-8\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await?;
    let _ = socket.shutdown().await;
    Ok(())
}

pub enum OAuthInput {
    Callback(String),
    Manual(String),
}

/// Race the loopback callback server against a manual paste prompt.
pub async fn wait_for_code(
    interaction: &mut dyn AuthInteraction,
    callback: Option<LoopbackCallback>,
    message: &str,
    placeholder: &str,
    wait_timeout: Duration,
) -> Result<OAuthInput> {
    let prompt = AuthPrompt::ManualCode {
        message: message.to_string(),
        placeholder: Some(placeholder.to_string()),
    };
    match callback {
        Some(callback) => {
            let callback_wait = timeout(wait_timeout, callback.wait());
            let manual = interaction.prompt(prompt);
            tokio::pin!(callback_wait);
            tokio::pin!(manual);
            tokio::select! {
                result = &mut callback_wait => match result {
                    Ok(Ok(code)) => Ok(OAuthInput::Callback(code)),
                    Ok(Err(error)) => Err(error),
                    Err(_) => Err(HiloError::Auth("OAuth login timed out".to_string())),
                },
                result = &mut manual => Ok(OAuthInput::Manual(result?)),
            }
        }
        None => {
            let manual = interaction.prompt(prompt);
            match timeout(wait_timeout, manual).await {
                Ok(result) => Ok(OAuthInput::Manual(result?)),
                Err(_) => Err(HiloError::Auth("OAuth login timed out".to_string())),
            }
        }
    }
}

pub async fn wait_seconds(seconds: u64) {
    sleep(Duration::from_secs(seconds.max(1))).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_sha256_vector() {
        // RFC 7636 test vector: verifier -> S256 challenge.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = base64url(Sha256::digest(verifier.as_bytes()).as_slice());
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn parses_redirect_urls_codes_and_fragments() {
        assert_eq!(
            parse_authorization_input("http://localhost:1455/auth/callback?code=abc&state=xyz"),
            ParsedAuthInput {
                code: Some("abc".into()),
                state: Some("xyz".into())
            }
        );
        assert_eq!(
            parse_authorization_input("code-1#state-1"),
            ParsedAuthInput {
                code: Some("code-1".into()),
                state: Some("state-1".into())
            }
        );
        assert_eq!(
            parse_authorization_input("raw-code"),
            ParsedAuthInput {
                code: Some("raw-code".into()),
                state: None
            }
        );
        assert_eq!(
            parse_authorization_input("code=a%2Fb&state=s"),
            ParsedAuthInput {
                code: Some("a/b".into()),
                state: Some("s".into())
            }
        );
    }

    #[test]
    fn builds_and_parses_query_strings() {
        let query = build_query(&[("code_challenge", "a+b/c="), ("scope", "one two")]);
        assert_eq!(
            query_value(&query, "code_challenge").as_deref(),
            Some("a+b/c=")
        );
        assert_eq!(query_value(&query, "scope").as_deref(), Some("one two"));
    }

    #[test]
    fn decodes_jwt_payload() {
        let payload =
            base64url(br#"{"https://api.openai.com/auth":{"chatgpt_account_id":"acct_1"}}"#);
        let token = format!("header.{payload}.signature");
        let value = decode_jwt_payload(&token).unwrap();
        assert_eq!(
            value["https://api.openai.com/auth"]["chatgpt_account_id"],
            "acct_1"
        );
    }
}
