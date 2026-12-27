//! Web v2 browser backend construction from configuration.

use std::{sync::Arc, time::Duration};

use crate::config::Config;

/// Build the CDP web-v2 configuration from `[web_v2]`.
fn web_v2_config(config: &Config) -> hilo_web_v2::Config {
    let timeout = Duration::from_secs(config.web_v2.timeout_secs.max(1));
    hilo_web_v2::Config {
        chrome_path: config.web_v2.chrome_path.clone(),
        search_engine: hilo_web_v2::SearchEngine::from_name(&config.web_v2.search_engine),
        headless: config.web_v2.headless,
        no_sandbox: config.web_v2.no_sandbox,
        timeout,
        launch_timeout: timeout.max(Duration::from_secs(15)),
    }
}

/// Build the CDP web-search backend from the `[web_v2]` configuration. Chrome
/// is launched lazily on the first search, so this never blocks or fails here.
pub(super) fn web_v2_backend(config: &Config) -> Arc<dyn hilo_web_v2::SearchBackend> {
    Arc::new(hilo_web_v2::WebSearchV2::new(web_v2_config(config)))
}

/// Build the persistent CDP computer-use backend. Chrome is launched lazily on
/// the first `navigate` action and kept alive for the turn's later tool calls.
pub(super) fn web_v2_computer_backend(config: &Config) -> Arc<dyn hilo_web_v2::ComputerBackend> {
    Arc::new(hilo_web_v2::WebComputerV2::new(web_v2_config(config)))
}
