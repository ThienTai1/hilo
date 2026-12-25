//! Search-engine strategies and the orchestration that turns a query into
//! results by driving a [`Browser`] to a search engine and running an in-page
//! extraction script.
//!
//! The extraction runs inside the rendered page (so JavaScript-heavy results
//! are available) and returns a JSON array of `{title, url, snippet}`. The
//! orchestration is unit-tested with [`mock::MockBrowser`], so no live Chrome or
//! network is required for the test suite.

use serde_json::Value;
use url::Url;

use crate::engine::Browser;
use crate::error::{Result, WebError};
use crate::policy::validate_url;

/// A single organic search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Supported search backends. DuckDuckGo's HTML endpoint is the default: it is
/// server-rendered and the most stable to scrape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Google,
    Bing,
}

impl SearchEngine {
    /// Parse a configuration string (case-insensitive).
    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "google" => Self::Google,
            "bing" => Self::Bing,
            _ => Self::DuckDuckGo,
        }
    }

    /// The canonical name used in configuration and output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "duckduckgo",
            Self::Google => "google",
            Self::Bing => "bing",
        }
    }

    /// Build and policy-validate the search results URL for `query`.
    pub fn search_url(&self, query: &str) -> Result<Url> {
        let base = match self {
            Self::DuckDuckGo => "https://html.duckduckgo.com/html/",
            Self::Google => "https://www.google.com/search",
            Self::Bing => "https://www.bing.com/search/",
        };
        let mut url =
            Url::parse(base).map_err(|e| WebError::InvalidUrl(base.to_string(), e.to_string()))?;
        url.query_pairs_mut().append_pair("q", query);
        validate_url(url.as_str())
    }

    /// The JavaScript expression evaluated in the rendered page. It must return
    /// a JSON-serializable array of `{title, url, snippet}` objects.
    fn extract_js(self) -> &'static str {
        match self {
            Self::DuckDuckGo => DDG_JS,
            Self::Google => GOOGLE_JS,
            Self::Bing => BING_JS,
        }
    }
}

/// Drive `browser` to the engine's results page and extract up to `limit`
/// results for `query`.
pub async fn search(
    browser: &mut dyn Browser,
    engine: SearchEngine,
    query: &str,
    limit: usize,
) -> Result<Vec<SearchResult>> {
    let query = query.trim();
    if query.is_empty() {
        return Err(WebError::Browser("search query must not be empty".into()));
    }
    let limit = limit.clamp(1, 25);

    let url = engine.search_url(query)?;
    browser.goto(&url).await?;
    let value = browser.evaluate(engine.extract_js()).await?;
    parse_results(&value, limit)
}

/// Coerce the extraction script's return value into results.
fn parse_results(value: &Value, limit: usize) -> Result<Vec<SearchResult>> {
    let array = value.as_array().ok_or_else(|| {
        WebError::Browser("search extraction did not return a list of results".into())
    })?;
    let mut results = Vec::new();
    for item in array {
        if results.len() >= limit {
            break;
        }
        let url = item.get("url").and_then(Value::as_str).unwrap_or("").trim();
        if url.is_empty() || !url.starts_with("http") {
            continue;
        }
        let title = normalize_whitespace(item.get("title").and_then(Value::as_str).unwrap_or(""));
        let snippet =
            normalize_whitespace(item.get("snippet").and_then(Value::as_str).unwrap_or(""));
        results.push(SearchResult {
            title: if title.is_empty() {
                url.to_string()
            } else {
                title
            },
            url: url.to_string(),
            snippet,
        });
    }
    Ok(results)
}

/// Collapse runs of whitespace (including newlines injected by `innerText`)
/// into single spaces. Used to tidy snippets before they reach the model.
pub fn normalize_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_was_space && !out.is_empty() {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

const DDG_JS: &str = r#"
(() => {
  const results = [];
  const seen = new Set();
  const anchors = document.querySelectorAll('a.result__a, .result__body a[href]');
  anchors.forEach((a) => {
    // Skip explicitly marked ad blocks.
    if (a.closest('.result--ad, .result__ad, [data-ad]')) return;
    let href = a.href || a.getAttribute('href') || '';
    try {
      const u = new URL(href, location.href);
      if (u.hostname.endsWith('duckduckgo.com') && u.searchParams.has('uddg')) {
        href = u.searchParams.get('uddg');
      }
    } catch (e) {}
    if (!href || !/^https?:\/\//i.test(href)) return;
    try {
      // Sponsored entries stay as duckduckgo.com redirect URLs (y.js trackers)
      // even after the uddg decoding attempt above.
      if (new URL(href).hostname.endsWith('duckduckgo.com')) return;
    } catch (e) { return; }
    if (seen.has(href)) return;
    seen.add(href);
    const body = a.closest('.result__body') || a.closest('.result') || a.parentElement;
    let snippet = '';
    if (body) {
      const s = body.querySelector('.result__snippet');
      if (s) snippet = s.innerText || s.textContent || '';
    }
    const title = (a.innerText || a.textContent || '').trim();
    if (title) results.push({ title, url: href, snippet: (snippet || '').trim() });
  });
  return results;
})()
"#;

const GOOGLE_JS: &str = r#"
(() => {
  const results = [];
  const seen = new Set();
  document.querySelectorAll('a[href^="http"]').forEach((a) => {
    const href = a.href;
    const h3 = a.querySelector('h3');
    if (!href || !h3 || seen.has(href)) return;
    if (a.closest('#tads, .ads-ad, [data-text-ad], #ad, #ads')) return;
    try {
      const u = new URL(href);
      if (u.hostname.endsWith('google.com')) return;
    } catch (e) { return; }
    seen.add(href);
    const container = a.closest('div.g, div[data-sokoban-container]') || a.parentElement;
    let snippet = '';
    if (container) {
      const s = container.querySelector('.VwiC3b, .yDYNvb, [data-sncf], .lEBKkf');
      if (s) snippet = s.innerText || s.textContent || '';
    }
    results.push({ title: (h3.innerText || '').trim(), url: href, snippet: (snippet || '').trim() });
  });
  return results;
})()
"#;

const BING_JS: &str = r#"
(() => {
  // Bing wraps organic links in bing.com/ck/a redirects whose real target is
  // base64-encoded in the `u` query param (with an "a1" marker prefix).
  const decode = (href) => {
    try {
      const u = new URL(href, location.href);
      if (!u.hostname.endsWith('bing.com') || !u.pathname.startsWith('/ck/')) return href;
      const enc0 = u.searchParams.get('u') || '';
      if (!enc0) return href;
      for (const cand of [enc0.replace(/^a\d/, ''), enc0]) {
        try {
          let e = cand.replace(/-/g, '+').replace(/_/g, '/').replace(/ /g, '+');
          while (e.length % 4) e += '=';
          const dec = atob(e);
          if (/^https?:\/\//i.test(dec)) return dec;
        } catch (err) {}
      }
      return href;
    } catch (e) { return href; }
  };
  const results = [];
  const seen = new Set();
  document.querySelectorAll('li.b_algo h2 a, .b_algo h2 a').forEach((a) => {
    // Sponsored entries carry the b_ad marker on their container.
    if (a.closest('.b_ad, .b_adtag, [data-sbt="ads"]')) return;
    const href = decode(a.href);
    if (!href || !/^https?:\/\//i.test(href) || seen.has(href)) return;
    seen.add(href);
    const container = a.closest('li.b_algo, .b_algo') || a.parentElement;
    let snippet = '';
    if (container) {
      const s = container.querySelector('.b_caption p, .b_lineclamp2, .b_paractl, p');
      if (s) snippet = s.innerText || s.textContent || '';
    }
    results.push({ title: (a.innerText || '').trim(), url: href, snippet: (snippet || '').trim() });
  });
  return results;
})()
"#;

#[cfg(test)]
pub mod mock {
    //! An in-memory [`Browser`] for unit tests. It records the URLs it was sent
    //! to and returns a canned extraction payload.

    use async_trait::async_trait;
    use serde_json::Value;
    use url::Url;

    use crate::engine::Browser;
    use crate::error::Result;

    pub struct MockBrowser {
        pub visited: Vec<String>,
        pub extraction: Value,
        pub evaluate_error: Option<String>,
    }

    impl MockBrowser {
        pub fn with_results(extraction: Value) -> Self {
            Self {
                visited: Vec::new(),
                extraction,
                evaluate_error: None,
            }
        }
    }

    #[async_trait]
    impl Browser for MockBrowser {
        async fn goto(&mut self, url: &Url) -> Result<()> {
            self.visited.push(url.as_str().to_string());
            Ok(())
        }

        async fn evaluate(&mut self, js: &str) -> Result<Value> {
            if let Some(err) = &self.evaluate_error {
                // Mimic a page where the extraction script cannot run.
                let _ = js;
                return Err(crate::error::WebError::Evaluation(err.clone()));
            }
            Ok(self.extraction.clone())
        }

        async fn title(&mut self) -> Result<String> {
            Ok("mock".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mock::MockBrowser;
    use serde_json::json;

    fn results_json() -> Value {
        json!([
            { "title": "Rust language", "url": "https://www.rust-lang.org/", "snippet": "A language empowering everyone" },
            { "title": "", "url": "https://doc.rust-lang.org/", "snippet": "Official docs" },
            { "title": "bad", "url": "not-a-url", "snippet": "" },
            { "title": "third", "url": "https://example.com/three", "snippet": "  spaced   out  " }
        ])
    }

    #[tokio::test]
    async fn search_navigates_to_the_engine_url_and_parses_results() {
        let mut browser = MockBrowser::with_results(results_json());
        let results = search(&mut browser, SearchEngine::DuckDuckGo, "rust", 10)
            .await
            .unwrap();

        assert_eq!(browser.visited.len(), 1);
        assert!(browser.visited[0].starts_with("https://html.duckduckgo.com/html/?q="));
        assert!(browser.visited[0].contains("rust"));

        // "not-a-url" is skipped; the empty-title result falls back to its URL.
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].title, "Rust language");
        assert_eq!(results[0].url, "https://www.rust-lang.org/");
        assert_eq!(results[1].title, "https://doc.rust-lang.org/");
        assert_eq!(results[2].url, "https://example.com/three");
    }

    #[tokio::test]
    async fn search_respects_the_limit() {
        let mut browser = MockBrowser::with_results(results_json());
        let results = search(&mut browser, SearchEngine::Bing, "rust", 2)
            .await
            .unwrap();
        assert_eq!(results.len(), 2);
        assert!(browser.visited[0].starts_with("https://www.bing.com/search/?q="));
    }

    #[tokio::test]
    async fn search_rejects_an_empty_query() {
        let mut browser = MockBrowser::with_results(results_json());
        let err = search(&mut browser, SearchEngine::Google, "   ", 5)
            .await
            .unwrap_err();
        assert!(matches!(err, WebError::Browser(_)));
        assert!(browser.visited.is_empty());
    }

    #[tokio::test]
    async fn search_errors_when_extraction_is_not_a_list() {
        let mut browser = MockBrowser::with_results(json!({"unexpected": true}));
        let err = search(&mut browser, SearchEngine::DuckDuckGo, "rust", 5)
            .await
            .unwrap_err();
        assert!(matches!(err, WebError::Browser(_)));
    }

    #[tokio::test]
    async fn search_propagates_evaluation_errors() {
        let mut browser = MockBrowser::with_results(json!([]));
        browser.evaluate_error = Some("ReferenceError: x is not defined".into());
        let err = search(&mut browser, SearchEngine::DuckDuckGo, "rust", 5)
            .await
            .unwrap_err();
        assert!(matches!(err, WebError::Evaluation(_)));
    }

    #[test]
    fn engine_names_round_trip() {
        assert_eq!(SearchEngine::from_name("Google"), SearchEngine::Google);
        assert_eq!(SearchEngine::from_name("  BING "), SearchEngine::Bing);
        assert_eq!(
            SearchEngine::from_name("nonsense"),
            SearchEngine::DuckDuckGo
        );
        assert_eq!(SearchEngine::default(), SearchEngine::DuckDuckGo);
        assert_eq!(SearchEngine::Google.as_str(), "google");
    }

    #[test]
    fn search_urls_are_policy_validated() {
        for engine in [
            SearchEngine::DuckDuckGo,
            SearchEngine::Google,
            SearchEngine::Bing,
        ] {
            let url = engine.search_url("hello world").unwrap();
            assert!(url.as_str().contains("hello%20world") || url.as_str().contains("hello+world"));
        }
    }

    #[test]
    fn normalize_whitespace_collapses_runs() {
        assert_eq!(normalize_whitespace("  a   b\nc  "), "a b c");
        assert_eq!(normalize_whitespace(""), "");
    }
}
