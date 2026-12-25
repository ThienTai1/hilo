//! Live smoke tests for the real Chrome DevTools Protocol path.
//!
//! These are `#[ignore]`d because they launch a real browser and hit the
//! network, so they never run in the normal suite (which must stay offline).
//! Run them explicitly when you want to verify against a real Chrome:
//!
//! ```text
//! cargo test -p hilo-web-v2 -- --ignored --nocapture
//! ```
//!
//! Point `HILO_WEB_V2_CHROME_PATH` at a Chrome/Chromium binary if it is not
//! auto-discovered, and set `HILO_WEB_V2_NO_SANDBOX=1` in containers/CI.

use std::time::Duration;

use hilo_web_v2::{Config, SearchBackend, SearchEngine, WebSearchV2};

fn config(engine: SearchEngine) -> Config {
    Config {
        chrome_path: std::env::var("HILO_WEB_V2_CHROME_PATH").ok(),
        search_engine: engine,
        headless: true,
        no_sandbox: std::env::var("HILO_WEB_V2_NO_SANDBOX").is_ok(),
        timeout: Duration::from_secs(45),
        launch_timeout: Duration::from_secs(20),
    }
}

#[tokio::test]
#[ignore = "launches a real browser and requires network"]
async fn live_duckduckgo_search_returns_http_results() {
    let backend = WebSearchV2::new(config(SearchEngine::DuckDuckGo));
    let results = backend
        .search("rust programming language", 5)
        .await
        .expect("live search should succeed");

    assert!(!results.is_empty(), "expected at least one result");
    for result in &results {
        assert!(
            result.url.starts_with("http"),
            "result url should be http(s): {}",
            result.url
        );
    }
    println!("first result: {} — {}", results[0].title, results[0].url);
}

#[tokio::test]
#[ignore = "launches a real browser and requires network"]
async fn live_search_respects_the_limit() {
    let backend = WebSearchV2::new(config(SearchEngine::DuckDuckGo));
    let results = backend.search("chrome devtools protocol", 3).await.unwrap();
    assert!(results.len() <= 3, "expected at most 3 results");
}

#[tokio::test]
#[ignore = "launches a real browser and requires network"]
async fn live_bing_search_returns_results() {
    let backend = WebSearchV2::new(config(SearchEngine::Bing));
    let results = backend
        .search("rust programming language", 5)
        .await
        .expect("live Bing search should succeed");
    assert!(
        !results.is_empty(),
        "expected at least one organic Bing result"
    );
    for result in &results {
        assert!(
            !result.url.contains("/ck/a"),
            "organic result should be decoded, not a bing redirect: {}",
            result.url
        );
    }
}
