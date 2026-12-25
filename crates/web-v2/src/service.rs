//! High-level service: configuration and the [`SearchBackend`] trait that the
//! Hilo tool adapter depends on. Keeping the trait here (instead of in core)
//! lets the tool be tested with a mock backend and the real CDP backend be
//! swapped in without touching core logic.

use std::time::Duration;

use async_trait::async_trait;

use crate::cdp::chrome::{Chrome, ChromeConfig};
use crate::engine::{CdpBrowser, EngineConfig};
use crate::error::Result;
use crate::search::{SearchEngine, SearchResult, search};

/// Everything the CDP web search needs, derived from Hilo's `[web_v2]` config.
#[derive(Debug, Clone)]
pub struct Config {
    /// Explicit Chrome/Chromium executable; `None` auto-discovers.
    pub chrome_path: Option<String>,
    /// Which search engine to drive.
    pub search_engine: SearchEngine,
    /// Run Chrome headless (recommended for agents).
    pub headless: bool,
    /// Pass `--no-sandbox` (containers/CI only).
    pub no_sandbox: bool,
    /// Per-command and per-page timeout.
    pub timeout: Duration,
    /// How long to wait for Chrome to open its DevTools endpoint.
    pub launch_timeout: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            chrome_path: None,
            search_engine: SearchEngine::DuckDuckGo,
            headless: true,
            no_sandbox: false,
            timeout: Duration::from_secs(30),
            launch_timeout: Duration::from_secs(15),
        }
    }
}

impl Config {
    pub(crate) fn chrome_config(&self) -> ChromeConfig {
        ChromeConfig {
            chrome_path: self.chrome_path.clone(),
            headless: self.headless,
            launch_timeout: self.launch_timeout,
            no_sandbox: self.no_sandbox,
        }
    }

    pub(crate) fn engine_config(&self) -> EngineConfig {
        EngineConfig {
            timeout: self.timeout,
            ..EngineConfig::default()
        }
    }
}

/// A source of web search results. Implemented by [`WebSearchV2`] (real Chrome
/// over CDP) and by test mocks.
#[async_trait]
pub trait SearchBackend: Send + Sync + std::fmt::Debug {
    /// Run a web search and return up to `limit` results.
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>>;
}

/// CDP-powered web search. Each call launches an isolated headless Chrome, runs
/// the search, and tears the browser down, so there is no shared state between
/// searches.
#[derive(Debug)]
pub struct WebSearchV2 {
    config: Config,
}

impl WebSearchV2 {
    pub fn new(config: Config) -> Self {
        Self { config }
    }

    /// The search engine this backend drives.
    pub fn search_engine(&self) -> SearchEngine {
        self.config.search_engine
    }
}

#[async_trait]
impl SearchBackend for WebSearchV2 {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>> {
        let mut chrome = Chrome::launch(&self.config.chrome_config()).await?;
        // Run the search even if it fails so Chrome is always torn down.
        let outcome = async {
            let mut browser = CdpBrowser::connect(&chrome, self.config.engine_config()).await?;
            let results = search(&mut browser, self.config.search_engine, query, limit).await;
            browser.close().await;
            results
        }
        .await;
        chrome.close().await;
        outcome
    }
}
