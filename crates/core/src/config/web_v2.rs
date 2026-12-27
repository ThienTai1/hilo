//! Opt-in Chrome DevTools Protocol web-search configuration.

use serde::{Deserialize, Serialize};

use super::defaults::{default_true, default_web_v2_engine, default_web_v2_timeout};

/// Opt-in configuration for the Chrome DevTools Protocol web search
/// (`web_search_v2`). Disabled by default because it launches a real browser;
/// enable it to give the agent keyless, JavaScript-rendered web search.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebV2Config {
    /// Register the `web_search_v2` tool when true.
    #[serde(default)]
    pub enabled: bool,
    /// Explicit Chrome/Chromium executable; discovered automatically when None.
    #[serde(default)]
    pub chrome_path: Option<String>,
    /// Search engine to drive: "duckduckgo" (default), "google", or "bing".
    #[serde(default = "default_web_v2_engine")]
    pub search_engine: String,
    /// Run Chrome headless (recommended for agents).
    #[serde(default = "default_true")]
    pub headless: bool,
    /// Pass `--no-sandbox` to Chrome; only for containers/CI.
    #[serde(default)]
    pub no_sandbox: bool,
    /// Per-command and per-page timeout in seconds.
    #[serde(default = "default_web_v2_timeout")]
    pub timeout_secs: u64,
}

impl Default for WebV2Config {
    fn default() -> Self {
        Self {
            enabled: false,
            chrome_path: None,
            search_engine: default_web_v2_engine(),
            headless: true,
            no_sandbox: false,
            timeout_secs: default_web_v2_timeout(),
        }
    }
}
