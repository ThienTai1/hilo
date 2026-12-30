//! Provider login, credential storage, and request auth resolution.
//!
//! Hilo stores credentials in a Pi-compatible `auth.json` (mode `0600`) and
//! resolves request auth in this order:
//!
//! 1. the endpoint's explicit `api_key_env`, when set and non-empty;
//! 2. the provider's conventional environment variables;
//! 3. the stored credential in `auth.json`.
//!
//! OAuth credentials are refreshed under a process-wide lock when they are
//! within five minutes of expiry. Provider adapters call
//! [`AuthManager::resolve`] per request so refreshed tokens and dynamic base
//! URLs (GitHub Copilot) always apply.

pub mod flows;
pub mod interaction;
pub mod oauth;
pub mod store;

use std::{env, sync::Arc};

use tokio::sync::Mutex;

pub use interaction::{AuthEvent, AuthInteraction, AuthOption, AuthPrompt};
pub use oauth::{ParsedAuthInput, decode_jwt_payload, parse_authorization_input};
pub use store::{AUTH_FILE_ENV, AuthStore, Credential};

use crate::error::{HiloError, Result};

/// The method a login flow saves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethodKind {
    ApiKey,
    OAuth,
}

impl AuthMethodKind {
    pub fn id(self) -> &'static str {
        match self {
            AuthMethodKind::ApiKey => "api_key",
            AuthMethodKind::OAuth => "oauth",
        }
    }
}

/// Public description of a provider supported by login/status.
#[derive(Debug, Clone, Copy)]
pub struct ProviderSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub api_key_label: Option<&'static str>,
    pub subscription_name: Option<&'static str>,
    pub api_key_envs: &'static [&'static str],
    pub aliases: &'static [&'static str],
}

/// Known auth providers. IDs match Pi's `auth.json` keys where possible.
pub const PROVIDERS: &[ProviderSpec] = &[
    ProviderSpec {
        id: "anthropic",
        name: "Anthropic",
        api_key_label: Some("Anthropic API key"),
        subscription_name: Some("Anthropic (Claude Pro/Max)"),
        api_key_envs: &["ANTHROPIC_OAUTH_TOKEN", "ANTHROPIC_API_KEY"],
        aliases: &["claude"],
    },
    ProviderSpec {
        id: "openai",
        name: "OpenAI",
        api_key_label: Some("OpenAI API key"),
        subscription_name: None,
        api_key_envs: &["OPENAI_API_KEY"],
        aliases: &[],
    },
    ProviderSpec {
        id: "openai-codex",
        name: "OpenAI Codex",
        api_key_label: None,
        subscription_name: Some("OpenAI (ChatGPT Plus/Pro)"),
        api_key_envs: &[],
        aliases: &["codex", "chatgpt"],
    },
    ProviderSpec {
        id: "google",
        name: "Google",
        api_key_label: Some("Gemini API key"),
        subscription_name: Some("Google AI Ultra plan"),
        api_key_envs: &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        aliases: &["gemini"],
    },
    ProviderSpec {
        id: "github-copilot",
        name: "GitHub Copilot",
        api_key_label: Some("GitHub Copilot token"),
        subscription_name: Some("GitHub Copilot"),
        api_key_envs: &["COPILOT_GITHUB_TOKEN"],
        aliases: &["copilot"],
    },
    ProviderSpec {
        id: "openrouter",
        name: "OpenRouter",
        api_key_label: Some("OpenRouter API key"),
        subscription_name: Some("OpenRouter OAuth"),
        api_key_envs: &["OPENROUTER_API_KEY"],
        aliases: &[],
    },
    ProviderSpec {
        id: "deepseek",
        name: "DeepSeek",
        api_key_label: Some("DeepSeek API key"),
        subscription_name: None,
        api_key_envs: &["DEEPSEEK_API_KEY"],
        aliases: &[],
    },
];

pub fn canonical_provider(input: &str) -> Option<&'static str> {
    let normalized = input.trim().to_ascii_lowercase();
    PROVIDERS
        .iter()
        .find(|spec| spec.id == normalized || spec.aliases.iter().any(|alias| *alias == normalized))
        .map(|spec| spec.id)
}

pub fn provider_spec(id: &str) -> Option<&'static ProviderSpec> {
    let id = canonical_provider(id)?;
    PROVIDERS.iter().find(|spec| spec.id == id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthMethod {
    pub id: &'static str,
    pub kind: AuthMethodKind,
    pub label: String,
    pub description: Option<String>,
}

pub fn provider_methods(id: &str) -> Vec<AuthMethod> {
    let Some(spec) = provider_spec(id) else {
        return Vec::new();
    };
    let mut methods = Vec::new();
    if let Some(label) = spec.api_key_label {
        methods.push(AuthMethod {
            id: "api_key",
            kind: AuthMethodKind::ApiKey,
            label: "API key".to_string(),
            description: Some(label.to_string()),
        });
    }
    if let Some(label) = spec.subscription_name {
        methods.push(AuthMethod {
            id: "oauth",
            kind: AuthMethodKind::OAuth,
            label: if spec.id == "openrouter" {
                "Sign in with OpenRouter".to_string()
            } else if spec.id == "anthropic" {
                "Sign in with Claude Pro/Max".to_string()
            } else if spec.id == "openai-codex" {
                "Sign in with ChatGPT Plus/Pro".to_string()
            } else if spec.id == "google" {
                "Sign in with Google (AI Ultra)".to_string()
            } else {
                format!("Sign in with {label}")
            },
            description: Some(label.to_string()),
        });
    }
    methods
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthKind {
    ApiKey,
    OAuth,
}

/// Request credentials resolved for one provider.
#[derive(Debug, Clone)]
pub struct ResolvedAuth {
    pub kind: AuthKind,
    /// API key or OAuth access token, depending on `kind`.
    pub token: String,
    /// Credential-specific base URL (GitHub Copilot proxy endpoint).
    pub base_url: Option<String>,
    /// Account identifier (OpenAI Codex `chatgpt-account-id`).
    pub account_id: Option<String>,
    /// Human-readable origin, never containing the secret.
    pub source: String,
}

impl ResolvedAuth {
    pub fn is_oauth(&self) -> bool {
        self.kind == AuthKind::OAuth
    }
}

#[derive(Debug, Clone, Default)]
pub struct LoginOptions {
    /// Skip the API-key/OAuth method picker and use API-key auth.
    pub force_api_key: bool,
}

#[derive(Debug, Clone)]
pub struct LoginOutcome {
    pub provider: String,
    pub name: String,
    pub method: AuthMethodKind,
    pub credential_type: &'static str,
}

/// Non-secret status for one provider. Safe to print in the CLI or TUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthStatus {
    pub provider: String,
    pub name: String,
    pub configured: bool,
    pub stored_type: Option<String>,
    pub source: Option<String>,
    pub account_id: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub expires_soon: bool,
}

#[derive(Clone)]
pub struct AuthManager {
    store: AuthStore,
    refresh_lock: Arc<Mutex<()>>,
}

impl AuthManager {
    pub fn new(store: AuthStore) -> Self {
        Self {
            store,
            refresh_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn from_env() -> Self {
        Self::new(AuthStore::from_env())
    }

    pub fn store(&self) -> &AuthStore {
        &self.store
    }

    /// Resolve auth for a request. `explicit_env` is the endpoint's
    /// `api_key_env`, checked before the provider's conventional variables.
    pub async fn resolve(
        &self,
        provider: &str,
        explicit_env: Option<&str>,
    ) -> Result<Option<ResolvedAuth>> {
        let provider = canonical_provider(provider).unwrap_or(provider);

        if let Some(env_name) = explicit_env
            && let Some(value) = env_value(env_name)
        {
            return Ok(Some(env_auth(provider, env_name, value)));
        }
        if let Some(spec) = provider_spec(provider) {
            for env_name in spec.api_key_envs {
                if let Some(value) = env_value(env_name) {
                    return Ok(Some(env_auth(provider, env_name, value)));
                }
            }
        }

        let Some(mut credential) = self.store.get(provider)? else {
            return Ok(None);
        };

        if let Credential::Oauth {
            expires, refresh, ..
        } = &credential
            && !refresh.is_empty()
            && needs_refresh(*expires)
        {
            let _guard = self.refresh_lock.lock().await;
            let Some(current) = self.store.get(provider)? else {
                return Ok(None);
            };
            credential = current;
            if let Credential::Oauth {
                expires, refresh, ..
            } = &credential
                && !refresh.is_empty()
                && needs_refresh(*expires)
            {
                let refreshed = flows::refresh_credential(provider, credential.clone()).await?;
                self.store.set(provider, refreshed.clone())?;
                credential = refreshed;
            }
        }

        Ok(credential_to_auth(provider, &credential))
    }

    pub async fn login(
        &self,
        provider: Option<&str>,
        options: LoginOptions,
        interaction: &mut dyn AuthInteraction,
    ) -> Result<LoginOutcome> {
        let provider = match provider {
            Some(input) => canonical_provider(input).ok_or_else(|| {
                HiloError::Auth(format!(
                    "unknown auth provider '{input}'; supported providers: {}",
                    PROVIDERS
                        .iter()
                        .map(|spec| spec.id)
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?,
            None => {
                let options: Vec<AuthOption> = PROVIDERS
                    .iter()
                    .map(|spec| {
                        let methods = provider_methods(spec.id)
                            .into_iter()
                            .map(|method| method.label)
                            .collect::<Vec<_>>()
                            .join(" / ");
                        AuthOption::new(spec.id, spec.name).with_description(methods)
                    })
                    .collect();
                let selected = interaction
                    .prompt(AuthPrompt::select(
                        "Select a provider to sign in to:",
                        options,
                        None,
                    ))
                    .await?;
                canonical_provider(&selected)
                    .ok_or_else(|| HiloError::Auth(format!("unknown auth provider '{selected}'")))?
            }
        };
        let spec = provider_spec(provider).expect("canonical provider has a spec");
        let methods = provider_methods(provider);
        if methods.is_empty() {
            return Err(HiloError::Auth(format!(
                "provider '{provider}' has no interactive login method"
            )));
        }

        let method = if options.force_api_key {
            methods
                .iter()
                .find(|method| method.kind == AuthMethodKind::ApiKey)
                .cloned()
                .ok_or_else(|| {
                    HiloError::Auth(format!(
                        "provider '{provider}' does not support API-key login; use browser/device sign-in"
                    ))
                })?
        } else if methods.len() == 1 {
            methods[0].clone()
        } else {
            let options: Vec<AuthOption> = methods
                .iter()
                .map(|method| {
                    let mut option = AuthOption::new(method.id, method.label.clone());
                    if let Some(description) = &method.description {
                        option = option.with_description(description.clone());
                    }
                    option
                })
                .collect();
            let default = methods.first().map(|method| method.id.to_string());
            let selected = interaction
                .prompt(AuthPrompt::select(
                    format!("Select authentication method for {}:", spec.name),
                    options,
                    default,
                ))
                .await?;
            methods
                .iter()
                .find(|method| method.id == selected)
                .cloned()
                .ok_or_else(|| HiloError::Auth(format!("unknown auth method '{selected}'")))?
        };

        let credential = flows::login_provider(provider, method.kind, interaction).await?;
        self.store.set(provider, credential.clone())?;
        interaction.notify(AuthEvent::Info(format!(
            "Logged in to {} ({}) — saved to {}",
            spec.name,
            method.label,
            self.store.path().display()
        )));
        Ok(LoginOutcome {
            provider: provider.to_string(),
            name: spec.name.to_string(),
            method: method.kind,
            credential_type: credential.kind(),
        })
    }

    pub fn logout(&self, provider: &str) -> Result<bool> {
        let provider = canonical_provider(provider)
            .ok_or_else(|| HiloError::Auth(format!("unknown auth provider '{provider}'")))?;
        self.store.delete(provider)
    }

    pub fn status(&self, provider: Option<&str>) -> Result<Vec<AuthStatus>> {
        let specs: Vec<&ProviderSpec> = match provider {
            Some(input) => {
                let id = canonical_provider(input)
                    .ok_or_else(|| HiloError::Auth(format!("unknown auth provider '{input}'")))?;
                vec![provider_spec(id).expect("canonical provider has a spec")]
            }
            None => PROVIDERS.iter().collect(),
        };
        let mut statuses = Vec::new();
        for spec in specs {
            let stored = self.store.get(spec.id)?;
            let env_var = spec
                .api_key_envs
                .iter()
                .copied()
                .find(|name| env_value(name).is_some());
            let (stored_type, account_id, expires_at_ms, expires_soon) = match &stored {
                Some(Credential::ApiKey { .. }) => (Some("api_key".to_string()), None, None, false),
                Some(Credential::Oauth {
                    expires,
                    account_id,
                    refresh,
                    ..
                }) => (
                    Some("oauth".to_string()),
                    account_id.clone(),
                    Some(*expires),
                    !refresh.is_empty() && needs_refresh(*expires),
                ),
                None => (None, None, None, false),
            };
            let source = if let Some(name) = env_var {
                Some(format!("environment ({name})"))
            } else {
                stored_type
                    .as_ref()
                    .map(|kind| format!("auth.json ({kind})"))
            };
            statuses.push(AuthStatus {
                provider: spec.id.to_string(),
                name: spec.name.to_string(),
                configured: stored.is_some() || env_var.is_some(),
                stored_type,
                source,
                account_id,
                expires_at_ms,
                expires_soon,
            });
        }
        Ok(statuses)
    }
}

fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn env_auth(provider: &str, env_name: &str, value: String) -> ResolvedAuth {
    let is_anthropic_oauth = provider == "anthropic"
        && (env_name == "ANTHROPIC_OAUTH_TOKEN" || value.starts_with("sk-ant-oat"));
    let base_url = if provider == "github-copilot" {
        Some(flows::copilot_base_url(&value, None))
    } else {
        None
    };
    ResolvedAuth {
        kind: if is_anthropic_oauth {
            AuthKind::OAuth
        } else {
            AuthKind::ApiKey
        },
        token: value,
        base_url,
        account_id: None,
        source: env_name.to_string(),
    }
}

fn credential_to_auth(provider: &str, credential: &Credential) -> Option<ResolvedAuth> {
    match credential {
        Credential::ApiKey { key, .. } => {
            let token = key.as_deref()?.trim();
            if token.is_empty() {
                return None;
            }
            let base_url = if provider == "github-copilot" {
                Some(flows::copilot_base_url(token, None))
            } else {
                None
            };
            Some(ResolvedAuth {
                kind: AuthKind::ApiKey,
                token: token.to_string(),
                base_url,
                account_id: None,
                source: "auth.json".to_string(),
            })
        }
        Credential::Oauth {
            access,
            account_id,
            enterprise_url,
            ..
        } => {
            let token = access.trim();
            if token.is_empty() {
                return None;
            }
            let base_url = if provider == "github-copilot" {
                Some(flows::copilot_base_url(token, enterprise_url.as_deref()))
            } else {
                None
            };
            let account_id = account_id.clone().or_else(|| {
                if provider == "openai-codex" {
                    flows::codex_account_id(token)
                } else {
                    None
                }
            });
            Some(ResolvedAuth {
                kind: AuthKind::OAuth,
                token: token.to_string(),
                base_url,
                account_id,
                source: "auth.json (OAuth)".to_string(),
            })
        }
    }
}

pub(crate) fn needs_refresh(expires_ms: u64) -> bool {
    expires_ms == 0 || oauth::now_ms().saturating_add(5 * 60 * 1000) >= expires_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonicalizes_provider_aliases() {
        assert_eq!(canonical_provider("claude"), Some("anthropic"));
        assert_eq!(canonical_provider("ChatGPT"), Some("openai-codex"));
        assert_eq!(canonical_provider("codex"), Some("openai-codex"));
        assert_eq!(canonical_provider("gemini"), Some("google"));
        assert_eq!(canonical_provider("copilot"), Some("github-copilot"));
        assert_eq!(canonical_provider("nope"), None);
    }

    #[tokio::test]
    async fn resolves_explicit_env_before_stored_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set("openai", Credential::api_key("stored-key"))
            .unwrap();
        let manager = AuthManager::new(store);
        let auth = manager
            .resolve("openai", Some("PATH"))
            .await
            .unwrap()
            .expect("PATH is set in the test environment");
        assert_eq!(auth.kind, AuthKind::ApiKey);
        assert_eq!(auth.source, "PATH");
    }

    #[tokio::test]
    async fn resolves_stored_api_key_without_env() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        store
            .set("openrouter", Credential::api_key("sk-or-test"))
            .unwrap();
        let manager = AuthManager::new(store);
        let auth = manager
            .resolve("openrouter", Some("HILO_TEST_MISSING_KEY_ENV"))
            .await
            .unwrap()
            .expect("stored key resolves");
        assert_eq!(auth.kind, AuthKind::ApiKey);
        assert_eq!(auth.token, "sk-or-test");
    }

    #[test]
    fn flags_oauth_tokens_within_five_minutes() {
        let now = oauth::now_ms();
        assert!(needs_refresh(now + 60_000));
        assert!(!needs_refresh(now + 10 * 60_000));
    }

    struct MockInteraction {
        answers: std::collections::VecDeque<String>,
        events: Vec<String>,
    }

    impl MockInteraction {
        fn new(answers: &[&str]) -> Self {
            Self {
                answers: answers.iter().map(|answer| answer.to_string()).collect(),
                events: Vec::new(),
            }
        }
    }

    #[async_trait::async_trait]
    impl AuthInteraction for MockInteraction {
        async fn prompt(&mut self, prompt: AuthPrompt) -> Result<String> {
            self.events.push(prompt.message().to_string());
            self.answers
                .pop_front()
                .ok_or_else(|| HiloError::Auth("no mock answer".to_string()))
        }

        fn notify(&mut self, event: AuthEvent) {
            match event {
                AuthEvent::Progress(message) | AuthEvent::Info(message) => {
                    self.events.push(message)
                }
                AuthEvent::Url { url, .. } => self.events.push(url),
                AuthEvent::DeviceCode { user_code, .. } => self.events.push(user_code),
            }
        }

        fn allow_browser(&self) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn login_api_key_persists_and_logout_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("auth.json"));
        let manager = AuthManager::new(store);
        let mut interaction = MockInteraction::new(&["sk-ant-test"]);
        let outcome = manager
            .login(
                Some("claude"),
                LoginOptions {
                    force_api_key: true,
                },
                &mut interaction,
            )
            .await
            .unwrap();
        assert_eq!(outcome.provider, "anthropic");
        assert_eq!(outcome.method, AuthMethodKind::ApiKey);
        assert_eq!(outcome.credential_type, "api_key");
        assert_eq!(
            manager.store().get("anthropic").unwrap(),
            Some(Credential::api_key("sk-ant-test"))
        );
        assert!(manager.logout("claude").unwrap());
        assert!(manager.store().get("anthropic").unwrap().is_none());
        assert!(!manager.logout("claude").unwrap());
    }

    #[tokio::test]
    async fn force_api_key_rejects_oauth_only_provider() {
        let dir = tempfile::tempdir().unwrap();
        let manager = AuthManager::new(AuthStore::new(dir.path().join("auth.json")));
        let mut interaction = MockInteraction::new(&[]);
        let error = manager
            .login(
                Some("openai-codex"),
                LoginOptions {
                    force_api_key: true,
                },
                &mut interaction,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("does not support API-key login"));
    }

    #[tokio::test]
    async fn login_prompts_for_provider_and_method() {
        let dir = tempfile::tempdir().unwrap();
        let manager = AuthManager::new(AuthStore::new(dir.path().join("auth.json")));
        // Provider select, method select (API key), then the secret.
        let mut interaction = MockInteraction::new(&["claude", "api_key", "sk-ant-test"]);
        let outcome = manager
            .login(None, LoginOptions::default(), &mut interaction)
            .await
            .unwrap();
        assert_eq!(outcome.provider, "anthropic");
        assert_eq!(outcome.method, AuthMethodKind::ApiKey);
        assert_eq!(
            manager.store().get("anthropic").unwrap(),
            Some(Credential::api_key("sk-ant-test"))
        );
    }

    #[test]
    fn status_reports_types_and_environment_source() {
        let dir = tempfile::tempdir().unwrap();
        let manager = AuthManager::new(AuthStore::new(dir.path().join("auth.json")));
        manager
            .store()
            .set("openai", Credential::api_key("sk-stored"))
            .unwrap();
        let status = manager.status(Some("openai")).unwrap();
        assert_eq!(status.len(), 1);
        assert!(status[0].configured);
        assert_eq!(status[0].stored_type.as_deref(), Some("api_key"));
        // If OPENAI_API_KEY is set in the test environment it wins over storage.
        if env::var("OPENAI_API_KEY").is_ok_and(|value| !value.trim().is_empty()) {
            assert!(
                status[0]
                    .source
                    .as_deref()
                    .is_some_and(|source| source.starts_with("environment"))
            );
        } else {
            assert_eq!(status[0].source.as_deref(), Some("auth.json (api_key)"));
        }
    }
}
