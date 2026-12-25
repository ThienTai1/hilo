//! Debug helper: run a live search and dump what the search page actually
//! contains, so selectors can be tuned against reality.
//!
//! ```text
//! cargo run -p hilo-web-v2 --example debug_search -- "your query"
//! ```

use std::time::Duration;

use hilo_web_v2::cdp::chrome::{Chrome, ChromeConfig};
use hilo_web_v2::{Browser, CdpBrowser, SearchEngine};

#[tokio::main]
async fn main() -> hilo_web_v2::Result<()> {
    let engine = std::env::args()
        .nth(2)
        .map(|name| SearchEngine::from_name(&name))
        .unwrap_or(SearchEngine::DuckDuckGo);
    let query = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "rust programming language".to_string());

    let chrome_config = ChromeConfig {
        chrome_path: std::env::var("HILO_WEB_V2_CHROME_PATH").ok(),
        headless: true,
        launch_timeout: Duration::from_secs(20),
        no_sandbox: std::env::var("HILO_WEB_V2_NO_SANDBOX").is_ok(),
    };
    let mut chrome = Chrome::launch(&chrome_config).await?;
    println!("chrome launched, endpoint: {}", chrome.browser_ws_url);

    let mut browser = CdpBrowser::connect(&chrome, Default::default()).await?;
    let url = engine.search_url(&query)?;
    println!("engine: {} navigating to {url}", engine.as_str());
    browser.goto(&url).await?;

    let diag = browser
        .evaluate(
            r#"
      (() => {
        const count = (sel) => document.querySelectorAll(sel).length;
        const body = document.body;
        return {
          title: document.title,
          href: location.href,
          ready: document.readyState,
          text_len: body ? body.innerText.length : 0,
          text_head: body ? body.innerText.slice(0, 700) : "",
          counts: {
            result_a: count('a.result__a'),
            result_body: count('.result__body'),
            result_div: count('.result'),
            b_algo: count('li.b_algo'),
            g_div: count('div.g'),
            any_links: count('a[href]'),
            forms: count('form'),
          },
        };
      })()
    "#,
        )
        .await?;
    println!("{}", serde_json::to_string_pretty(&diag)?);

    // Also show what the production extraction script currently yields.
    let extracted = browser
        .evaluate(
            r#"
      (() => {
        const results = [];
        const seen = new Set();
        document.querySelectorAll('a.result__a, .result__body a[href]').forEach((a) => {
          let href = a.href || a.getAttribute('href') || '';
          try {
            const u = new URL(href, location.href);
            if (u.hostname.endsWith('duckduckgo.com') && u.searchParams.has('uddg')) {
              href = u.searchParams.get('uddg');
            }
          } catch (e) {}
          if (!href || !/^https?:\/\//i.test(href) || seen.has(href)) return;
          seen.add(href);
          results.push({ href, title: (a.innerText || '').trim().slice(0, 80) });
        });
        return results.slice(0, 10);
      })()
    "#,
        )
        .await?;
    println!(
        "extraction probe: {}",
        serde_json::to_string_pretty(&extracted)?
    );

    browser.close().await;
    chrome.close().await;
    Ok(())
}
