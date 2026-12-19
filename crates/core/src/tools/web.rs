use std::{collections::HashSet, time::Duration};

use async_trait::async_trait;
use futures_util::StreamExt;
use regex::{Captures, Regex};
use reqwest::{
    Client, Url,
    header::{ACCEPT, CONTENT_TYPE},
};
use serde_json::{Value, json};

use super::types::{Tool, ToolContext, ToolOutcome};

const DEFAULT_SEARCH_ENDPOINT: &str = "https://html.duckduckgo.com/html/";
const USER_AGENT_VALUE: &str =
    "Mozilla/5.0 (compatible; Hilo/0.2; +https://github.com/ThienTai1/hilo)";
const MAX_SEARCH_RESULTS: usize = 10;
const MIN_RAW_FETCH_BYTES: usize = 256 * 1024;
const MAX_RAW_FETCH_BYTES: usize = 2 * 1024 * 1024;

/// Search the public web through DuckDuckGo's HTML results page.
pub struct WebSearchTool {
    endpoint: String,
}

impl Default for WebSearchTool {
    fn default() -> Self {
        Self::new()
    }
}

impl WebSearchTool {
    pub fn new() -> Self {
        Self {
            endpoint: DEFAULT_SEARCH_ENDPOINT.to_string(),
        }
    }

    /// Build a search tool against a custom HTML results endpoint. The
    /// response must use DuckDuckGo-style `result__a` and `result__snippet`
    /// markup. This keeps tests and local mirrors off the public network.
    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
        }
    }
}

#[async_trait]
impl Tool for WebSearchTool {
    fn name(&self) -> &'static str {
        "web_search"
    }

    fn description(&self) -> &'static str {
        "Search the public web and return a short list of result titles, URLs, and snippets."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Search query" },
                "max_results": {
                    "type": "integer",
                    "description": "Maximum results to return (default 5, capped at 10)",
                    "minimum": 1,
                    "maximum": MAX_SEARCH_RESULTS
                }
            },
            "required": ["query"]
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(query) = args.get("query").and_then(Value::as_str) else {
            return ToolOutcome::error("web_search: missing required 'query' argument");
        };
        let query = query.trim();
        if query.is_empty() {
            return ToolOutcome::error("web_search: 'query' must not be empty");
        }
        let max_results = args
            .get("max_results")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(5)
            .clamp(1, MAX_SEARCH_RESULTS);

        let mut endpoint = match validate_http_url(&self.endpoint) {
            Ok(url) => url,
            Err(error) => return ToolOutcome::error(format!("web_search: {error}")),
        };
        endpoint.query_pairs_mut().append_pair("q", query);

        let client = match http_client(ctx.timeout) {
            Ok(client) => client,
            Err(error) => return ToolOutcome::error(format!("web_search: {error}")),
        };
        let response = match client
            .get(endpoint)
            .header(ACCEPT, "text/html,application/xhtml+xml")
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                return ToolOutcome::error(format!("web_search: request failed: {error}"));
            }
        };
        if !response.status().is_success() {
            return ToolOutcome::error(format!(
                "web_search: search endpoint returned HTTP {}",
                response.status().as_u16()
            ));
        }

        let body = match read_limited(response, raw_read_limit(ctx)).await {
            Ok(body) => body,
            Err(error) => return ToolOutcome::error(format!("web_search: {error}")),
        };
        let html = String::from_utf8_lossy(&body);
        let results = parse_search_results(&html, max_results);
        if results.is_empty() {
            return ToolOutcome::ok(format!("No web results found for '{query}'."));
        }

        let mut output = String::new();
        for (index, result) in results.iter().enumerate() {
            output.push_str(&format!(
                "{}. {}\n{}\n",
                index + 1,
                result.title,
                result.url
            ));
            if !result.snippet.is_empty() {
                output.push_str(&result.snippet);
                output.push('\n');
            }
            output.push('\n');
        }
        ToolOutcome::ok(ctx.truncate(output.trim_end()))
    }
}

/// Fetch a URL and return its body as Markdown, plain text, or raw HTML.
pub struct WebFetchTool;

#[async_trait]
impl Tool for WebFetchTool {
    fn name(&self) -> &'static str {
        "web_fetch"
    }

    fn description(&self) -> &'static str {
        "Fetch an HTTP or HTTPS URL and return its content. HTML is converted to Markdown by default; use format \"text\" for plain text or \"html\" for the raw response body."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": { "type": "string", "description": "HTTP or HTTPS URL to fetch" },
                "format": {
                    "type": "string",
                    "enum": ["markdown", "text", "html"],
                    "description": "Output format for HTML responses (default \"markdown\")"
                },
                "timeout_secs": {
                    "type": "integer",
                    "description": "Optional request timeout in seconds, capped by the configured tool timeout",
                    "minimum": 1
                }
            },
            "required": ["url"]
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(raw_url) = args.get("url").and_then(Value::as_str) else {
            return ToolOutcome::error("web_fetch: missing required 'url' argument");
        };
        let url = match validate_http_url(raw_url) {
            Ok(url) => url,
            Err(error) => return ToolOutcome::error(format!("web_fetch: {error}")),
        };
        let format = match args
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("markdown")
            .to_ascii_lowercase()
            .as_str()
        {
            "markdown" => "markdown",
            "text" => "text",
            "html" => "html",
            other => {
                return ToolOutcome::error(format!(
                    "web_fetch: unsupported format '{other}'; use markdown, text, or html"
                ));
            }
        };

        let timeout = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .map(|seconds| Duration::from_secs(seconds.max(1)).min(ctx.timeout))
            .unwrap_or(ctx.timeout);
        let client = match http_client(timeout) {
            Ok(client) => client,
            Err(error) => return ToolOutcome::error(format!("web_fetch: {error}")),
        };
        let response = match client
            .get(url)
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,text/plain,application/json;q=0.9,*/*;q=0.8",
            )
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => return ToolOutcome::error(format!("web_fetch: request failed: {error}")),
        };

        let status = response.status();
        if !status.is_success() {
            let body = read_limited(response, 4096).await.unwrap_or_default();
            let preview = clean_inline(&String::from_utf8_lossy(&body));
            let preview: String = preview.chars().take(200).collect();
            let suffix = if preview.is_empty() {
                String::new()
            } else {
                format!(": {preview}")
            };
            return ToolOutcome::error(format!("web_fetch: HTTP {}{suffix}", status.as_u16()));
        }

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !is_textual_content_type(&content_type) {
            let mime = content_type
                .split(';')
                .next()
                .unwrap_or("unknown")
                .trim()
                .to_string();
            return ToolOutcome::error(format!("web_fetch: unsupported content type '{mime}'"));
        }

        let body = match read_limited(response, raw_read_limit(ctx)).await {
            Ok(body) => body,
            Err(error) => return ToolOutcome::error(format!("web_fetch: {error}")),
        };
        let raw = String::from_utf8_lossy(&body);
        let mime = content_type.split(';').next().unwrap_or("").trim();
        let looks_html = mime == "text/html"
            || mime == "application/xhtml+xml"
            || raw.trim_start().starts_with("<!doctype html")
            || raw.trim_start().starts_with("<html");
        let rendered = match format {
            "html" => raw.into_owned(),
            "text" if looks_html => html_to_text(&raw),
            "markdown" if looks_html => html_to_markdown(&raw),
            _ => raw.into_owned(),
        };
        let rendered = if rendered.trim().is_empty() {
            "(empty response body)".to_string()
        } else {
            rendered
        };
        ToolOutcome::ok(ctx.truncate(&rendered))
    }
}

fn validate_http_url(raw: &str) -> Result<Url, String> {
    let raw = raw.trim();
    let url = Url::parse(raw).map_err(|error| format!("invalid URL '{raw}': {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "unsupported URL scheme '{}'; only http and https are allowed",
            url.scheme()
        ));
    }
    if url.host_str().is_none() {
        return Err(format!("URL '{raw}' has no host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("URL '{raw}' must not contain credentials"));
    }
    Ok(url)
}

fn http_client(timeout: Duration) -> Result<Client, String> {
    Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout.min(Duration::from_secs(15)))
        .redirect(reqwest::redirect::Policy::limited(10))
        .user_agent(USER_AGENT_VALUE)
        .build()
        .map_err(|error| format!("cannot build HTTP client: {error}"))
}

fn raw_read_limit(ctx: &ToolContext) -> usize {
    ctx.max_output_bytes
        .saturating_mul(8)
        .clamp(MIN_RAW_FETCH_BYTES, MAX_RAW_FETCH_BYTES)
}

async fn read_limited(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| format!("failed reading response body: {error}"))?;
        let remaining = limit.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        if chunk.len() > remaining {
            body.extend_from_slice(&chunk[..remaining]);
            break;
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn is_textual_content_type(content_type: &str) -> bool {
    let mime = content_type.split(';').next().unwrap_or("").trim();
    if mime.is_empty() {
        return true;
    }
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/x-javascript"
                | "application/x-www-form-urlencoded"
        )
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
}

struct SearchResult {
    title: String,
    url: String,
    snippet: String,
}

struct SnippetSpan {
    start: usize,
    text: String,
}

fn parse_search_results(html: &str, max_results: usize) -> Vec<SearchResult> {
    let anchor_re = Regex::new(r"(?is)<a\b([^>]*)>(.*?)</a>").expect("valid anchor regex");
    let snippet_re = Regex::new(r"(?is)<(?:a|div|td|span)\b([^>]*)>(.*?)</(?:a|div|td|span)>")
        .expect("valid snippet regex");

    let mut snippets = Vec::new();
    for caps in snippet_re.captures_iter(html) {
        let attrs = caps.get(1).map_or("", |m| m.as_str());
        let class = extract_attr(attrs, "class").unwrap_or_default();
        if class
            .split_whitespace()
            .any(|token| token == "result__snippet" || token == "result-snippet")
        {
            let start = caps.get(0).map_or(0, |m| m.start());
            let text = clean_inline(caps.get(2).map_or("", |m| m.as_str()));
            snippets.push(SnippetSpan { start, text });
        }
    }

    let mut results = Vec::new();
    let mut seen = HashSet::new();
    for caps in anchor_re.captures_iter(html) {
        let attrs = caps.get(1).map_or("", |m| m.as_str());
        let class = extract_attr(attrs, "class").unwrap_or_default();
        if !class
            .split_whitespace()
            .any(|token| token == "result__a" || token == "result-link")
        {
            continue;
        }
        let Some(href) = extract_attr(attrs, "href") else {
            continue;
        };
        let Some(url) = resolve_search_url(&href) else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let title = clean_inline(caps.get(2).map_or("", |m| m.as_str()));
        if title.is_empty() {
            continue;
        }
        let anchor_end = caps.get(0).map_or(0, |m| m.end());
        let snippet = snippets
            .iter()
            .find(|snippet| snippet.start >= anchor_end)
            .map(|snippet| snippet.text.clone())
            .unwrap_or_default();
        results.push(SearchResult {
            title,
            url,
            snippet,
        });
        if results.len() >= max_results {
            break;
        }
    }
    results
}

fn resolve_search_url(href: &str) -> Option<String> {
    let href = decode_entities(href.trim());
    if href.is_empty()
        || href.starts_with('#')
        || href.to_ascii_lowercase().starts_with("javascript:")
    {
        return None;
    }
    let base = Url::parse("https://duckduckgo.com").ok()?;
    let parsed = if href.starts_with("//") {
        Url::parse(&format!("https:{href}")).ok()?
    } else if href.starts_with('/') {
        base.join(&href).ok()?
    } else {
        Url::parse(&href).ok()?
    };
    let is_duckduckgo = parsed
        .host_str()
        .is_some_and(|host| host == "duckduckgo.com" || host.ends_with(".duckduckgo.com"));
    if is_duckduckgo && parsed.path().starts_with("/l/") {
        let target = parsed
            .query_pairs()
            .find(|(key, _)| key == "uddg")
            .map(|(_, value)| value.into_owned())?;
        return validate_http_url(&target).ok().map(|url| url.to_string());
    }
    validate_http_url(parsed.as_str())
        .ok()
        .map(|url| url.to_string())
}

fn extract_attr(attrs: &str, name: &str) -> Option<String> {
    let pattern = format!(
        r#"(?is)\b{}\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+))"#,
        regex::escape(name)
    );
    let regex = Regex::new(&pattern).ok()?;
    let caps = regex.captures(attrs)?;
    caps.get(1)
        .or_else(|| caps.get(2))
        .or_else(|| caps.get(3))
        .map(|value| value.as_str().to_string())
}

fn clean_inline(html: &str) -> String {
    let stripped = Regex::new(r"(?s)<[^>]*>")
        .expect("valid tag regex")
        .replace_all(html, " ");
    let decoded = decode_entities(&stripped);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn html_to_text(html: &str) -> String {
    let html = remove_comments(html);
    let html = remove_ignored_blocks(&html);
    let block_end = Regex::new(
        r"(?is)</?(?:p|div|section|article|header|footer|main|aside|nav|figure|figcaption|table|thead|tbody|tfoot|tr|ul|ol|li|blockquote|h[1-6]|pre)\b[^>]*>|<br\b[^>]*>",
    )
    .expect("valid block regex");
    let with_breaks = block_end.replace_all(&html, "\n");
    let stripped = Regex::new(r"(?s)<[^>]*>")
        .expect("valid tag regex")
        .replace_all(&with_breaks, " ");
    let decoded = decode_entities(&stripped);
    let mut lines = Vec::new();
    for line in decoded.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            if lines.last().is_some_and(|last: &String| !last.is_empty()) {
                lines.push(String::new());
            }
        } else {
            lines.push(line);
        }
    }
    let start = lines
        .iter()
        .position(|line| !line.is_empty())
        .unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .map_or(start, |index| index + 1);
    lines[start..end].join("\n")
}

fn html_to_markdown(html: &str) -> String {
    let html = remove_comments(html);
    let html = remove_ignored_blocks(&html);

    let mut code_blocks = Vec::new();
    let html = extract_code_blocks(&html, &mut code_blocks);
    let collapsed = Regex::new(r"\s+")
        .expect("valid whitespace regex")
        .replace_all(&html, " ")
        .into_owned();

    let links = Regex::new(r#"(?is)<a\b([^>]*)>(.*?)</a>"#).expect("valid link regex");
    let markdown = links
        .replace_all(&collapsed, |caps: &Captures| {
            let attrs = caps.get(1).map_or("", |m| m.as_str());
            let text = clean_inline(caps.get(2).map_or("", |m| m.as_str()));
            let href = extract_attr(attrs, "href")
                .map(|href| decode_entities(href.trim()))
                .unwrap_or_default();
            if href.is_empty() || text.is_empty() {
                text
            } else {
                format!("[{text}]({href})")
            }
        })
        .into_owned();

    let images = Regex::new(r"(?is)<img\b([^>]*)/?>").expect("valid image regex");
    let markdown = images
        .replace_all(&markdown, |caps: &Captures| {
            let attrs = caps.get(1).map_or("", |m| m.as_str());
            let alt = extract_attr(attrs, "alt").unwrap_or_default();
            let src = extract_attr(attrs, "src")
                .map(|src| decode_entities(src.trim()))
                .unwrap_or_default();
            if src.is_empty() {
                String::new()
            } else {
                format!("![{}]({src})", clean_inline(&alt))
            }
        })
        .into_owned();

    let markdown = replace_inline(
        &markdown,
        r"(?is)<(?:strong|b)\b[^>]*>(.*?)</(?:strong|b)>",
        |text| format!("**{}**", clean_inline(text)),
    );
    let markdown = replace_inline(
        &markdown,
        r"(?is)<(?:em|i)\b[^>]*>(.*?)</(?:em|i)>",
        |text| format!("*{}*", clean_inline(text)),
    );
    // Headings need their level preserved, so handle them with a dedicated
    // closure instead of the simple inline helper.
    let headings =
        Regex::new(r"(?is)<h([1-6])\b[^>]*>(.*?)</h[1-6]\s*>").expect("valid heading regex");
    let markdown = headings
        .replace_all(&markdown, |caps: &Captures| {
            let level = caps
                .get(1)
                .and_then(|m| m.as_str().parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 6);
            let text = clean_inline(caps.get(2).map_or("", |m| m.as_str()));
            if text.is_empty() {
                String::new()
            } else {
                format!("\n\n{} {text}\n\n", "#".repeat(level))
            }
        })
        .into_owned();

    let markdown = Regex::new(r"(?is)<li\b[^>]*>")
        .expect("valid list item regex")
        .replace_all(&markdown, "\n- ")
        .into_owned();
    let markdown = Regex::new(r"(?is)</li\s*>")
        .expect("valid list item close regex")
        .replace_all(&markdown, "\n")
        .into_owned();
    let markdown = Regex::new(r"(?is)</?(?:ul|ol)\b[^>]*>")
        .expect("valid list regex")
        .replace_all(&markdown, "\n")
        .into_owned();
    let markdown = Regex::new(r"(?is)<blockquote\b[^>]*>")
        .expect("valid quote regex")
        .replace_all(&markdown, "\n> ")
        .into_owned();
    let markdown = Regex::new(r"(?is)</blockquote\s*>")
        .expect("valid quote close regex")
        .replace_all(&markdown, "\n")
        .into_owned();
    let markdown = Regex::new(r"(?is)<hr\b[^>]*>")
        .expect("valid hr regex")
        .replace_all(&markdown, "\n\n---\n\n")
        .into_owned();
    let markdown = Regex::new(r"(?is)<br\b[^>]*>")
        .expect("valid br regex")
        .replace_all(&markdown, "\n")
        .into_owned();
    let markdown = Regex::new(
        r"(?is)</?(?:p|div|section|article|header|footer|main|aside|nav|figure|figcaption|table|thead|tbody|tfoot|tr)\b[^>]*>",
    )
    .expect("valid block regex")
    .replace_all(&markdown, "\n\n")
    .into_owned();
    let markdown = Regex::new(r"(?is)<(?:td|th)\b[^>]*>")
        .expect("valid cell regex")
        .replace_all(&markdown, " ")
        .into_owned();
    let markdown = Regex::new(r"(?s)<[^>]*>")
        .expect("valid tag regex")
        .replace_all(&markdown, "")
        .into_owned();
    let markdown = decode_entities(&markdown);

    let placeholder = Regex::new("\u{E000}(\\d+)\u{E001}").expect("valid placeholder regex");
    let markdown = placeholder
        .replace_all(&markdown, |caps: &Captures| {
            caps.get(1)
                .and_then(|m| m.as_str().parse::<usize>().ok())
                .and_then(|index| code_blocks.get(index).cloned())
                .unwrap_or_default()
        })
        .into_owned();
    normalize_markdown(&markdown)
}

fn replace_inline(text: &str, pattern: &str, render: impl Fn(&str) -> String) -> String {
    let regex = Regex::new(pattern).expect("valid inline regex");
    regex
        .replace_all(text, |caps: &Captures| {
            let inner = caps.get(1).map_or("", |m| m.as_str());
            render(inner)
        })
        .into_owned()
}

fn remove_comments(html: &str) -> String {
    Regex::new(r"(?s)<!--.*?-->")
        .expect("valid comment regex")
        .replace_all(html, " ")
        .into_owned()
}

fn remove_ignored_blocks(html: &str) -> String {
    let mut output = html.to_string();
    for tag in [
        "head", "script", "style", "noscript", "svg", "template", "iframe",
    ] {
        let regex = Regex::new(&format!(r"(?is)<{tag}\b[^>]*>.*?</{tag}\s*>"))
            .expect("valid ignored block regex");
        output = regex.replace_all(&output, " ").into_owned();
    }
    output
}

fn extract_code_blocks(html: &str, blocks: &mut Vec<String>) -> String {
    let regex = Regex::new(r"(?is)<pre\b[^>]*>(.*?)</pre\s*>").expect("valid pre regex");
    let tag = Regex::new(r"(?s)<[^>]*>").expect("valid tag regex");
    let mut output = String::new();
    let mut last = 0;
    for caps in regex.captures_iter(html) {
        let Some(full) = caps.get(0) else {
            continue;
        };
        output.push_str(&html[last..full.start()]);
        let inner = caps.get(1).map_or("", |m| m.as_str());
        let text = decode_entities(&tag.replace_all(inner, ""));
        let text = text.trim_matches('\n');
        let text = if text.trim().is_empty() { "" } else { text };
        blocks.push(format!("```\n{text}\n```"));
        output.push_str(&format!("\n\u{E000}{}\u{E001}\n", blocks.len() - 1));
        last = full.end();
    }
    output.push_str(&html[last..]);
    output
}

fn normalize_markdown(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut in_code = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        let fence = line.trim_start().starts_with("```");
        if fence {
            in_code = !in_code;
            lines.push(line.trim().to_string());
            continue;
        }
        if in_code {
            lines.push(line.to_string());
            continue;
        }
        let line = line.trim();
        if line.is_empty() {
            if lines.last().is_some_and(|last| !last.is_empty()) {
                lines.push(String::new());
            }
        } else {
            lines.push(line.to_string());
        }
    }
    let start = lines
        .iter()
        .position(|line| !line.is_empty())
        .unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .map_or(start, |index| index + 1);
    lines[start..end].join("\n")
}

fn decode_entities(text: &str) -> String {
    let regex =
        Regex::new(r"&(#x[0-9a-fA-F]+|#[0-9]+|[a-zA-Z][a-zA-Z0-9]+);").expect("valid entity regex");
    regex
        .replace_all(text, |caps: &Captures| {
            let entity = caps.get(1).map_or("", |m| m.as_str());
            let replacement = match entity {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" => Some("'".to_string()),
                "nbsp" => Some(" ".to_string()),
                "ndash" => Some("–".to_string()),
                "mdash" => Some("—".to_string()),
                "hellip" => Some("…".to_string()),
                "lsquo" => Some("‘".to_string()),
                "rsquo" => Some("’".to_string()),
                "ldquo" => Some("“".to_string()),
                "rdquo" => Some("”".to_string()),
                "copy" => Some("©".to_string()),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|ch| ch.to_string())
                }
                _ if entity.starts_with('#') => entity[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|ch| ch.to_string()),
                _ => None,
            };
            replacement.unwrap_or_else(|| caps.get(0).map_or("", |m| m.as_str()).to_string())
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_html_to_markdown() {
        let html = r#"<!doctype html>
            <html><head><title>Ignored</title><style>.x { color: red; }</style></head>
            <body>
              <h1>Hello &amp; welcome</h1>
              <p>Read <a href="https://example.com/a?x=1&amp;y=2">the <strong>guide</strong></a>.</p>
              <pre><code>fn main() {
    println!("hi");
}</code></pre>
              <ul><li>One</li><li>Two</li></ul>
              <script>alert("bad")</script>
            </body></html>"#;
        let markdown = html_to_markdown(html);
        assert!(markdown.contains("# Hello & welcome"), "{markdown}");
        assert!(
            markdown.contains("[the guide](https://example.com/a?x=1&y=2)"),
            "{markdown}"
        );
        assert!(markdown.contains("```\nfn main() {"), "{markdown}");
        assert!(markdown.contains("println!(\"hi\");"), "{markdown}");
        assert!(markdown.contains("- One"), "{markdown}");
        assert!(!markdown.contains("alert"), "{markdown}");
        assert!(!markdown.contains("color: red"), "{markdown}");
    }

    #[test]
    fn converts_html_to_plain_text() {
        let text = html_to_text(
            "<body><h1>Title</h1><p>Hello&nbsp;<b>world</b></p><script>x()</script></body>",
        );
        assert!(text.contains("Title"));
        assert!(text.contains("Hello world"));
        assert!(!text.contains("x()"));
    }

    #[test]
    fn parses_duckduckgo_results_and_redirect_urls() {
        let html = r#"
            <div class="result">
              <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa&amp;rut=abc">Example <b>A</b></a>
              <a class="result__snippet" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa">First &amp; snippet</a>
            </div>
            <div class="result">
              <a class="result__a" href="https://example.org/b">Second result</a>
              <div class="result__snippet">Second snippet</div>
            </div>"#;
        let results = parse_search_results(html, 10);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "Example A");
        assert_eq!(results[0].url, "https://example.com/a");
        assert_eq!(results[0].snippet, "First & snippet");
        assert_eq!(results[1].url, "https://example.org/b");
        assert_eq!(results[1].snippet, "Second snippet");
    }

    #[test]
    fn rejects_non_http_urls() {
        assert!(validate_http_url("file:///etc/passwd").is_err());
        assert!(validate_http_url("https://example.com").is_ok());
        assert!(validate_http_url("https://user:pass@example.com").is_err());
    }
}
