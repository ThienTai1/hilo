//! Provider login and token refresh flows.
//!
//! Each provider follows Pi's public OAuth/API-key flows. Network calls are
//! bounded by [`DEFAULT_TOKEN_TIMEOUT`]; login flows are bounded by
//! [`DEFAULT_LOGIN_TIMEOUT`]. Nothing here talks to a terminal: prompts and
//! progress go through [`AuthInteraction`].

mod anthropic;
mod codex;
mod copilot;
mod dispatch;
mod google;
mod http;
mod openrouter;
#[cfg(test)]
mod tests;

pub use codex::codex_account_id;
pub use copilot::copilot_base_url;
pub use dispatch::{login_provider, refresh_credential};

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
