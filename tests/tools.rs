use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use hilo::{
    config::RuntimeConfig,
    tools::{
        ComputerUseTool, Risk, Tool, ToolContext, WebSearchTool, WebSearchV2Tool, default_registry,
    },
};
use hilo_web_v2::{
    ComputerAction, ComputerBackend, ComputerObservation, KeyModifier, MouseButton, PageElement,
    PageSnapshot, SearchBackend, SearchResult, WebError,
};

fn context(root: &Path) -> ToolContext {
    ToolContext::new(root.canonicalize().unwrap(), &RuntimeConfig::default())
}

async fn serve_once(
    body: &'static str,
    content_type: &'static str,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let read = socket.read(&mut buf).await.unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buf[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    });
    (format!("http://{addr}/"), handle)
}

#[test]
fn default_registry_exposes_only_the_enabled_tool_set() {
    let tools = default_registry();
    assert_eq!(
        tools.names(),
        vec![
            "ask_user",
            "bash",
            "edit",
            "glob",
            "grep",
            "read",
            "web_fetch",
            "web_search",
            "write"
        ]
    );

    assert_eq!(
        hilo_core::tools::subagent_registry(true).names(),
        vec!["glob", "grep", "read", "web_fetch", "web_search"]
    );
    assert_eq!(
        hilo_core::tools::subagent_registry(false).names(),
        vec![
            "bash",
            "edit",
            "glob",
            "grep",
            "read",
            "web_fetch",
            "web_search",
            "write"
        ]
    );
}

#[tokio::test]
async fn grep_and_glob_tools_search_the_repository() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/main.rs"),
        "fn main() {\n    println!(\"needle\");\n}\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("README.md"), "needle in docs\n").unwrap();
    let ctx = context(dir.path());
    let tools = default_registry();

    let grep = tools
        .execute(&ctx, "grep", json!({ "pattern": "needle", "glob": "*.rs" }))
        .await;
    assert!(!grep.is_error, "{}", grep.content);
    assert!(grep.content.contains("src/main.rs:2:"));
    assert!(!grep.content.contains("README.md"));

    let glob = tools
        .execute(&ctx, "glob", json!({ "pattern": "**/*.rs" }))
        .await;
    assert!(!glob.is_error, "{}", glob.content);
    assert!(glob.content.contains("src/main.rs"));
    assert!(!glob.content.contains("README.md"));
    assert_eq!(
        tools.risk("grep", &json!({ "pattern": "x" })),
        Some(Risk::ReadOnly)
    );
    assert_eq!(
        tools.risk("glob", &json!({ "pattern": "*" })),
        Some(Risk::ReadOnly)
    );
}

#[tokio::test]
async fn write_read_edit_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tools = default_registry();

    let written = tools
        .execute(
            &ctx,
            "write",
            json!({ "path": "notes.txt", "content": "hello\nworld\n" }),
        )
        .await;
    assert!(!written.is_error, "{}", written.content);

    let read = tools
        .execute(&ctx, "read", json!({ "path": "notes.txt" }))
        .await;
    assert!(!read.is_error);
    assert!(read.content.contains("hello"));

    let edited = tools
        .execute(
            &ctx,
            "edit",
            json!({ "path": "notes.txt", "old_string": "world", "new_string": "rust" }),
        )
        .await;
    assert!(!edited.is_error, "{}", edited.content);

    let read = tools
        .execute(&ctx, "read", json!({ "path": "notes.txt" }))
        .await;
    assert!(read.content.contains("rust"));
    assert!(!read.content.contains("world"));
}

#[tokio::test]
async fn edit_and_write_expose_unified_diff_previews_before_execution() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.txt"), "hello\nworld\n").unwrap();
    let ctx = context(dir.path());
    let tools = default_registry();

    let edit = tools.get("edit").unwrap();
    let edit_preview = edit
        .approval_preview(
            &ctx,
            &json!({ "path": "notes.txt", "old_string": "world", "new_string": "rust" }),
        )
        .expect("edit preview");
    assert!(edit_preview.contains("--- a/notes.txt"), "{edit_preview}");
    assert!(edit_preview.contains("-world"), "{edit_preview}");
    assert!(edit_preview.contains("+rust"), "{edit_preview}");

    let write = tools.get("write").unwrap();
    let create_preview = write
        .approval_preview(&ctx, &json!({ "path": "new.txt", "content": "fresh\n" }))
        .expect("write preview");
    assert!(create_preview.contains("--- /dev/null"), "{create_preview}");
    assert!(create_preview.contains("+++ b/new.txt"), "{create_preview}");
    assert!(create_preview.contains("+fresh"), "{create_preview}");

    let overwrite_preview = write
        .approval_preview(
            &ctx,
            &json!({ "path": "notes.txt", "content": "hello\nrust\n" }),
        )
        .expect("overwrite preview");
    assert!(overwrite_preview.contains("-world"), "{overwrite_preview}");
    assert!(overwrite_preview.contains("+rust"), "{overwrite_preview}");

    assert!(
        std::fs::read_to_string(dir.path().join("notes.txt")).unwrap() == "hello\nworld\n",
        "previews must not modify files"
    );
    assert!(!dir.path().join("new.txt").exists());
}

#[tokio::test]
async fn edit_requires_unique_match_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tools = default_registry();
    tools
        .execute(
            &ctx,
            "write",
            json!({ "path": "a.txt", "content": "x\nx\n" }),
        )
        .await;

    let result = tools
        .execute(
            &ctx,
            "edit",
            json!({ "path": "a.txt", "old_string": "x", "new_string": "y" }),
        )
        .await;
    assert!(result.is_error);
    assert!(result.content.contains("occurs 2 times"));
}

#[tokio::test]
async fn file_tools_reject_paths_outside_repository() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tools = default_registry();

    let write = tools
        .execute(
            &ctx,
            "write",
            json!({ "path": "../escape.txt", "content": "nope" }),
        )
        .await;
    assert!(write.is_error);
    assert!(write.content.contains("escapes the repository root"));

    let read = tools
        .execute(&ctx, "read", json!({ "path": "/etc/passwd" }))
        .await;
    assert!(read.is_error);
}

#[tokio::test]
async fn bash_runs_and_reports_exit_status() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tools = default_registry();

    let result = tools
        .execute(&ctx, "bash", json!({ "command": "echo hilo" }))
        .await;
    assert!(!result.is_error, "{}", result.content);
    assert!(result.content.contains("hilo"));
    assert!(result.content.contains("[exit 0]"));
}

#[tokio::test]
async fn web_search_parses_tinyfish_json_from_a_local_endpoint() {
    let json = r#"{"total_results":2,"page":0,"results":[
        {"position":1,"title":"Rust language","url":"https://example.com/rust","snippet":"A systems programming language","site_name":"Example"},
        {"position":2,"title":"Rust docs","url":"https://example.org/docs","snippet":"Official documentation","site_name":"Example Org"}
    ]}"#;
    let (endpoint, server) = serve_once(json, "application/json").await;
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let outcome = WebSearchTool::with_endpoint(endpoint)
        .with_api_key("test-key")
        .execute(&ctx, json!({ "query": "rust", "max_results": 2 }))
        .await;
    server.await.unwrap();

    assert!(!outcome.is_error, "{}", outcome.content);
    assert!(outcome.content.contains("1. Rust language"));
    assert!(outcome.content.contains("https://example.com/rust"));
    assert!(outcome.content.contains("A systems programming language"));
    assert!(outcome.content.contains("https://example.org/docs"));
}

#[tokio::test]
async fn web_search_reports_invalid_tinyfish_json() {
    let (endpoint, server) = serve_once("not-json", "text/html; charset=utf-8").await;
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let outcome = WebSearchTool::with_endpoint(endpoint)
        .with_api_key("test-key")
        .execute(&ctx, json!({ "query": "neural network" }))
        .await;
    server.await.unwrap();

    assert!(outcome.is_error);
    assert!(outcome.content.contains("TinyFish returned invalid JSON"));
}

#[tokio::test]
async fn web_fetch_converts_html_to_markdown_from_a_local_server() {
    let html = r#"<!doctype html>
        <html><head><title>Test page</title><style>body { color: red; }</style></head>
        <body>
          <h1>Test page</h1>
          <p>Hello <a href="https://example.com/more">world</a>.</p>
          <script>alert("bad")</script>
        </body></html>"#;
    let (endpoint, server) = serve_once(html, "text/html; charset=utf-8").await;
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tools = default_registry();
    let outcome = tools
        .execute(&ctx, "web_fetch", json!({ "url": endpoint }))
        .await;
    server.await.unwrap();

    assert!(!outcome.is_error, "{}", outcome.content);
    assert!(
        outcome.content.contains("# Test page"),
        "{}",
        outcome.content
    );
    assert!(
        outcome
            .content
            .contains("[world](https://example.com/more)"),
        "{}",
        outcome.content
    );
    assert!(!outcome.content.contains("alert"));
    assert!(!outcome.content.contains("color: red"));
}

#[tokio::test]
async fn web_fetch_rejects_non_http_urls() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tools = default_registry();
    let outcome = tools
        .execute(&ctx, "web_fetch", json!({ "url": "file:///etc/passwd" }))
        .await;
    assert!(outcome.is_error);
    assert!(outcome.content.contains("only http and https"));
}

/// An in-memory search backend so `web_search_v2` can be tested without a
/// live browser or network.
#[derive(Debug)]
struct MockSearchBackend {
    results: Vec<SearchResult>,
    fail_with: Option<String>,
    seen_query: Mutex<Option<String>>,
    seen_limit: Mutex<Option<usize>>,
}

impl MockSearchBackend {
    fn ok(results: Vec<SearchResult>) -> Self {
        Self {
            results,
            fail_with: None,
            seen_query: Mutex::new(None),
            seen_limit: Mutex::new(None),
        }
    }

    fn failing(message: &str) -> Self {
        Self {
            results: Vec::new(),
            fail_with: Some(message.to_string()),
            seen_query: Mutex::new(None),
            seen_limit: Mutex::new(None),
        }
    }
}

#[async_trait]
impl SearchBackend for MockSearchBackend {
    async fn search(&self, query: &str, limit: usize) -> hilo_web_v2::Result<Vec<SearchResult>> {
        *self.seen_query.lock().unwrap() = Some(query.to_string());
        *self.seen_limit.lock().unwrap() = Some(limit);
        if let Some(message) = &self.fail_with {
            return Err(WebError::Browser(message.clone()));
        }
        Ok(self.results.clone())
    }
}

fn sample_results() -> Vec<SearchResult> {
    vec![
        SearchResult {
            title: "Rust language".into(),
            url: "https://www.rust-lang.org/".into(),
            snippet: "A language empowering everyone".into(),
        },
        SearchResult {
            title: "Rust docs".into(),
            url: "https://doc.rust-lang.org/".into(),
            snippet: "Official documentation".into(),
        },
    ]
}

#[test]
fn web_search_v2_is_read_only_and_not_in_the_default_registry() {
    let tool = WebSearchV2Tool::new(Arc::new(MockSearchBackend::ok(vec![])), "duckduckgo");
    assert_eq!(tool.name(), "web_search_v2");
    assert_eq!(tool.risk(&json!({ "query": "rust" })), Risk::ReadOnly);
    // The existing web_search registry is untouched: web_search_v2 is opt-in and
    // registered from the app wiring, not from default_registry().
    let names = default_registry().names();
    assert!(names.contains(&"web_search".to_string()));
    assert!(!names.contains(&"web_search_v2".to_string()));
}

#[tokio::test]
async fn web_search_v2_formats_results_like_web_search() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let backend = Arc::new(MockSearchBackend::ok(sample_results()));
    let tool = WebSearchV2Tool::new(Arc::clone(&backend) as Arc<dyn SearchBackend>, "duckduckgo");

    let outcome = tool.execute(&ctx, json!({ "query": "rust" })).await;
    assert!(!outcome.is_error, "{}", outcome.content);
    assert!(outcome.content.contains("1. Rust language"));
    assert!(outcome.content.contains("https://www.rust-lang.org/"));
    assert!(outcome.content.contains("A language empowering everyone"));
    assert!(outcome.content.contains("2. Rust docs"));
    assert!(outcome.content.contains("https://doc.rust-lang.org/"));

    assert_eq!(backend.seen_query.lock().unwrap().as_deref(), Some("rust"));
    assert_eq!(*backend.seen_limit.lock().unwrap(), Some(5));
}

#[tokio::test]
async fn web_search_v2_reports_when_nothing_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tool = WebSearchV2Tool::new(Arc::new(MockSearchBackend::ok(vec![])), "duckduckgo");

    let outcome = tool.execute(&ctx, json!({ "query": "zzz nothing" })).await;
    assert!(!outcome.is_error);
    assert!(
        outcome
            .content
            .contains("No web results found for 'zzz nothing'")
    );
}

#[tokio::test]
async fn web_search_v2_maps_backend_errors_to_recoverable_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tool = WebSearchV2Tool::new(
        Arc::new(MockSearchBackend::failing(
            "could not find a Chrome/Chromium executable",
        )),
        "duckduckgo",
    );

    let outcome = tool.execute(&ctx, json!({ "query": "rust" })).await;
    assert!(outcome.is_error);
    assert!(outcome.content.starts_with("web_search_v2:"));
    assert!(outcome.content.contains("Chrome/Chromium executable"));
}

#[tokio::test]
async fn web_search_v2_requires_a_non_empty_query() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tool = WebSearchV2Tool::new(Arc::new(MockSearchBackend::ok(vec![])), "duckduckgo");

    let missing = tool.execute(&ctx, json!({})).await;
    assert!(missing.is_error);
    assert!(missing.content.contains("missing required 'query'"));

    let empty = tool.execute(&ctx, json!({ "query": "   " })).await;
    assert!(empty.is_error);
    assert!(empty.content.contains("must not be empty"));
}

#[tokio::test]
async fn web_search_v2_caps_and_forwards_max_results() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let backend = Arc::new(MockSearchBackend::ok(sample_results()));
    let tool = WebSearchV2Tool::new(Arc::clone(&backend) as Arc<dyn SearchBackend>, "bing");

    // Above the cap: clamped to 10.
    tool.execute(&ctx, json!({ "query": "rust", "max_results": 999 }))
        .await;
    assert_eq!(*backend.seen_limit.lock().unwrap(), Some(10));

    // Below the floor: clamped up to 1.
    tool.execute(&ctx, json!({ "query": "rust", "max_results": 0 }))
        .await;
    assert_eq!(*backend.seen_limit.lock().unwrap(), Some(1));
}

#[tokio::test]
async fn web_search_v2_exposes_an_approval_preview() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tool = WebSearchV2Tool::new(Arc::new(MockSearchBackend::ok(vec![])), "duckduckgo");

    let preview = tool
        .approval_preview(&ctx, &json!({ "query": "  rust lang  " }))
        .expect("preview");
    assert!(preview.contains("rust lang"), "{preview}");
    assert!(preview.contains("Chrome"), "{preview}");
}

/// An in-memory computer-use backend so `computer_use` can be tested without
/// launching Chrome or touching the network.
#[derive(Debug)]
struct MockComputerBackend {
    result: Result<ComputerObservation, String>,
    actions: Mutex<Vec<ComputerAction>>,
}

impl MockComputerBackend {
    fn ok(observation: ComputerObservation) -> Self {
        Self {
            result: Ok(observation),
            actions: Mutex::new(Vec::new()),
        }
    }

    fn failing(message: &str) -> Self {
        Self {
            result: Err(message.to_string()),
            actions: Mutex::new(Vec::new()),
        }
    }

    fn actions(&self) -> Vec<ComputerAction> {
        self.actions.lock().unwrap().clone()
    }
}

#[async_trait]
impl ComputerBackend for MockComputerBackend {
    async fn execute(&self, action: ComputerAction) -> hilo_web_v2::Result<ComputerObservation> {
        self.actions.lock().unwrap().push(action);
        self.result.clone().map_err(WebError::Browser)
    }
}

fn snapshot_observation() -> ComputerObservation {
    ComputerObservation {
        url: "https://example.com/dashboard".into(),
        title: "Dashboard".into(),
        viewport_width: 1280,
        viewport_height: 800,
        scroll_x: 0,
        scroll_y: 240,
        snapshot: Some(PageSnapshot {
            url: "https://example.com/dashboard".into(),
            title: "Dashboard".into(),
            viewport_width: 1280,
            viewport_height: 800,
            scroll_x: 0,
            scroll_y: 240,
            text: "Welcome back\nOpen settings".into(),
            text_truncated: true,
            elements: vec![
                PageElement {
                    index: 1,
                    tag: "button".into(),
                    role: "button".into(),
                    text: "Continue".into(),
                    x: 100,
                    y: 50,
                    width: 80,
                    height: 30,
                    focused: true,
                    href: None,
                },
                PageElement {
                    index: 2,
                    tag: "a".into(),
                    role: "link".into(),
                    text: "Docs".into(),
                    x: 200,
                    y: 80,
                    width: 40,
                    height: 20,
                    focused: false,
                    href: Some("https://example.com/docs".into()),
                },
            ],
        }),
        ..ComputerObservation::default()
    }
}

#[test]
fn computer_use_is_opt_in_and_classifies_actions() {
    let tool = ComputerUseTool::new(Arc::new(MockComputerBackend::ok(
        ComputerObservation::default(),
    )));
    assert_eq!(tool.name(), "computer_use");
    assert!(!tool.description().is_empty());
    for action in ["click", "move", "type", "key", "scroll"] {
        assert_eq!(tool.risk(&json!({ "action": action })), Risk::External);
    }
    for action in ["navigate", "snapshot", "wait", "back", "close"] {
        assert_eq!(tool.risk(&json!({ "action": action })), Risk::ReadOnly);
    }
    assert_eq!(
        tool.risk(&json!({ "action": "screenshot" })),
        Risk::RepositoryWrite
    );
    assert_eq!(
        tool.risk(&json!({ "action": "screenshot", "path": "shots/page.png" })),
        Risk::RepositoryWrite
    );
    assert_eq!(
        tool.risk(&json!({ "action": "screenshot", "inline": true })),
        Risk::ReadOnly
    );
    let names = default_registry().names();
    assert!(names.contains(&"web_search".to_string()));
    assert!(!names.contains(&"computer_use".to_string()));
    assert!(!names.contains(&"web_search_v2".to_string()));
}

#[tokio::test]
async fn computer_use_snapshot_formats_text_and_click_targets() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let backend = Arc::new(MockComputerBackend::ok(snapshot_observation()));
    let tool = ComputerUseTool::new(Arc::clone(&backend) as Arc<dyn ComputerBackend>);

    let outcome = tool
        .execute(&ctx, json!({ "action": "snapshot", "max_chars": 500 }))
        .await;
    assert!(!outcome.is_error, "{}", outcome.content);
    assert!(
        outcome
            .content
            .contains("URL: https://example.com/dashboard")
    );
    assert!(outcome.content.contains("Title: Dashboard"));
    assert!(
        outcome
            .content
            .contains("Viewport: 1280x800 (scroll 0, 240)")
    );
    assert!(outcome.content.contains("Welcome back\nOpen settings"));
    assert!(outcome.content.contains("page text truncated"));
    assert!(
        outcome
            .content
            .contains("#1 <button> role=button \"Continue\" at (100,50) 80x30 [focused]")
    );
    assert!(
        outcome
            .content
            .contains("#2 <a> role=link \"Docs\" at (200,80) 40x20 href=https://example.com/docs")
    );
    assert_eq!(
        backend.actions(),
        vec![ComputerAction::Snapshot { max_chars: 500 }]
    );
}

#[tokio::test]
async fn computer_use_forwards_interactions_and_clamps_values() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let backend = Arc::new(MockComputerBackend::ok(ComputerObservation {
        url: "https://example.com/".into(),
        title: "Example".into(),
        viewport_width: 1280,
        viewport_height: 800,
        ..ComputerObservation::default()
    }));
    let tool = ComputerUseTool::new(Arc::clone(&backend) as Arc<dyn ComputerBackend>);

    for args in [
        json!({ "action": "click", "x": 10, "y": 20, "button": "right", "clicks": 9 }),
        json!({ "action": "move", "x": 1.5, "y": 2.5 }),
        json!({ "action": "type", "text": "hello world" }),
        json!({
            "action": "key",
            "key": "a",
            "modifiers": ["ctrl", "control", "shift", "cmd"]
        }),
        json!({ "action": "scroll", "delta_y": 480 }),
        json!({ "action": "wait", "millis": 99999 }),
        json!({ "action": "resize", "width": 10, "height": 9000 }),
        json!({ "action": "back" }),
        json!({ "action": "forward" }),
        json!({ "action": "reload" }),
        json!({ "action": "close" }),
    ] {
        let outcome = tool.execute(&ctx, args).await;
        assert!(!outcome.is_error, "{}", outcome.content);
        assert!(outcome.content.contains("URL: https://example.com/"));
    }

    let actions = backend.actions();
    assert_eq!(
        actions[0],
        ComputerAction::Click {
            x: 10.0,
            y: 20.0,
            button: MouseButton::Right,
            clicks: 3,
        }
    );
    assert_eq!(actions[1], ComputerAction::Move { x: 1.5, y: 2.5 });
    assert_eq!(
        actions[2],
        ComputerAction::Type {
            text: "hello world".into()
        }
    );
    assert_eq!(
        actions[3],
        ComputerAction::Key {
            key: "a".into(),
            modifiers: vec![KeyModifier::Control, KeyModifier::Shift, KeyModifier::Meta],
        }
    );
    assert_eq!(
        actions[4],
        ComputerAction::Scroll {
            x: None,
            y: None,
            delta_x: 0.0,
            delta_y: 480.0,
        }
    );
    assert_eq!(actions[5], ComputerAction::Wait { millis: 15_000 });
    assert_eq!(
        actions[6],
        ComputerAction::Resize {
            width: 200,
            height: 4096,
        }
    );
    assert_eq!(actions[7], ComputerAction::Back);
    assert_eq!(actions[8], ComputerAction::Forward);
    assert_eq!(actions[9], ComputerAction::Reload);
    assert_eq!(actions[10], ComputerAction::Close);
}

#[tokio::test]
async fn computer_use_rejects_invalid_arguments_before_calling_backend() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let backend = Arc::new(MockComputerBackend::ok(ComputerObservation::default()));
    let tool = ComputerUseTool::new(Arc::clone(&backend) as Arc<dyn ComputerBackend>);

    for (args, needle) in [
        (json!({}), "missing required 'action'"),
        (json!({ "action": "fly" }), "unknown action 'fly'"),
        (
            json!({ "action": "navigate" }),
            "requires a non-empty 'url'",
        ),
        (
            json!({ "action": "navigate", "url": "http://127.0.0.1/" }),
            "blocked",
        ),
        (json!({ "action": "click", "y": 1 }), "requires numeric 'x'"),
        (
            json!({ "action": "click", "x": 1, "y": 2, "button": "side" }),
            "unknown mouse button",
        ),
        (json!({ "action": "type" }), "requires string 'text'"),
        (json!({ "action": "type", "text": "" }), "non-empty 'text'"),
        (
            json!({ "action": "key", "key": "a", "modifiers": ["ctrl", "hyper"] }),
            "unknown modifier",
        ),
        (json!({ "action": "scroll" }), "non-zero"),
        (
            json!({ "action": "resize", "width": 800 }),
            "requires integer 'height'",
        ),
        (
            json!({ "action": "screenshot", "path": "../escape.png" }),
            "escapes the repository root",
        ),
        (
            json!({ "action": "screenshot", "path": "  " }),
            "'path' must not be empty",
        ),
        (
            json!({ "action": "screenshot", "inline": "yes" }),
            "'inline' must be a boolean",
        ),
        (
            json!({ "action": "screenshot", "path": "shots/a.png", "inline": true }),
            "cannot be combined",
        ),
    ] {
        let outcome = tool.execute(&ctx, args).await;
        assert!(outcome.is_error, "expected error for: {outcome:?}");
        assert!(
            outcome.content.contains(needle),
            "expected '{needle}' in '{}'",
            outcome.content
        );
    }
    assert!(backend.actions().is_empty());
}

#[tokio::test]
async fn computer_use_saves_screenshots_by_default_and_prunes_old_files() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let backend = Arc::new(MockComputerBackend::ok(ComputerObservation {
        viewport_width: 1280,
        viewport_height: 800,
        screenshot_base64: Some("cG5n".into()),
        ..ComputerObservation::default()
    }));
    let tool = ComputerUseTool::new(Arc::clone(&backend) as Arc<dyn ComputerBackend>);

    let saved = tool
        .execute(
            &ctx,
            json!({ "action": "screenshot", "path": "shots/page.png" }),
        )
        .await;
    assert!(!saved.is_error, "{}", saved.content);
    assert!(
        saved
            .content
            .contains("Saved screenshot (3 bytes, 1280x800)")
    );
    assert!(saved.content.contains("shots/page.png"));
    assert_eq!(
        std::fs::read(dir.path().join("shots/page.png")).unwrap(),
        b"png"
    );

    let auto = tool.execute(&ctx, json!({ "action": "screenshot" })).await;
    assert!(!auto.is_error, "{}", auto.content);
    assert!(auto.content.contains(".hilo/screenshots/screenshot-"));
    let auto_dir = dir.path().join(".hilo/screenshots");
    assert_eq!(
        std::fs::read_to_string(auto_dir.join(".gitignore")).unwrap(),
        "*\n"
    );
    let auto_files = |dir: &std::path::Path| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.starts_with("screenshot-") && name.ends_with(".png"))
            .collect();
        names.sort();
        names
    };
    assert_eq!(auto_files(&auto_dir).len(), 1);

    // Default screenshots are bounded: oldest files are removed beyond 50.
    for _ in 0..55 {
        let outcome = tool.execute(&ctx, json!({ "action": "screenshot" })).await;
        assert!(!outcome.is_error, "{}", outcome.content);
    }
    let files = auto_files(&auto_dir);
    assert_eq!(files.len(), 50);
    assert!(files.iter().all(|name| auto_dir.join(name).is_file()));
}

#[tokio::test]
async fn computer_use_inline_screenshot_is_opt_in_and_capped() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let backend = Arc::new(MockComputerBackend::ok(ComputerObservation {
        viewport_width: 1280,
        viewport_height: 800,
        screenshot_base64: Some("cG5n".into()),
        ..ComputerObservation::default()
    }));
    let tool = ComputerUseTool::new(Arc::clone(&backend) as Arc<dyn ComputerBackend>);

    let inline = tool
        .execute(&ctx, json!({ "action": "screenshot", "inline": true }))
        .await;
    assert!(!inline.is_error, "{}", inline.content);
    assert!(inline.content.contains("data:image/png;base64,cG5n"));
    assert!(!dir.path().join(".hilo/screenshots").exists());

    let oversized = ComputerUseTool::new(Arc::new(MockComputerBackend::ok(ComputerObservation {
        screenshot_base64: Some("A".repeat(90_000)),
        ..ComputerObservation::default()
    })));
    let outcome = oversized
        .execute(&ctx, json!({ "action": "screenshot", "inline": true }))
        .await;
    assert!(outcome.is_error);
    assert!(outcome.content.contains("exceeding the 64 KiB cap"));
    assert!(outcome.content.contains("save it under .hilo/screenshots/"));
}

#[tokio::test]
async fn computer_use_exposes_approval_previews_and_backend_errors() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tool = ComputerUseTool::new(Arc::new(MockComputerBackend::failing(
        "Chrome/Chromium executable not found",
    )));

    assert!(
        tool.approval_preview(
            &ctx,
            &json!({ "action": "navigate", "url": "https://example.com" })
        )
        .unwrap()
        .contains("navigate Chrome to https://example.com")
    );
    assert!(
        tool.approval_preview(
            &ctx,
            &json!({ "action": "click", "x": 10, "y": 20, "button": "right", "clicks": 2 })
        )
        .unwrap()
        .contains("click right at (10, 20) x2")
    );
    assert!(
        tool.approval_preview(
            &ctx,
            &json!({ "action": "key", "key": "a", "modifiers": ["ctrl", "shift"] })
        )
        .unwrap()
        .contains("Ctrl+Shift+a")
    );
    assert!(
        tool.approval_preview(
            &ctx,
            &json!({ "action": "screenshot", "path": "shots/page.png" })
        )
        .unwrap()
        .contains("shots/page.png")
    );
    assert!(
        tool.approval_preview(&ctx, &json!({ "action": "screenshot" }))
            .unwrap()
            .contains(".hilo/screenshots/")
    );
    assert!(
        tool.approval_preview(&ctx, &json!({ "action": "screenshot", "inline": true }))
            .unwrap()
            .contains("inline PNG data")
    );

    let outcome = tool
        .execute(
            &ctx,
            json!({ "action": "navigate", "url": "https://example.com" }),
        )
        .await;
    assert!(outcome.is_error);
    assert!(outcome.content.starts_with("computer_use:"));
    assert!(
        outcome
            .content
            .contains("Chrome/Chromium executable not found")
    );

    let closed = ComputerUseTool::new(Arc::new(MockComputerBackend::ok(ComputerObservation {
        notice: Some("Browser session closed.".into()),
        ..ComputerObservation::default()
    })));
    let outcome = closed.execute(&ctx, json!({ "action": "close" })).await;
    assert!(!outcome.is_error);
    assert_eq!(outcome.content, "Browser session closed.");
}

/// End-to-end check through the real tool, real Chrome, and real network.
/// Ignored by default; run with:
/// ```text
/// cargo test --test tools live_web_search_v2 -- --ignored --nocapture
/// ```
#[tokio::test]
#[ignore = "launches a real browser and requires network"]
async fn live_web_search_v2_tool_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let backend: Arc<dyn SearchBackend> =
        Arc::new(hilo_web_v2::WebSearchV2::new(hilo_web_v2::Config {
            search_engine: hilo_web_v2::SearchEngine::DuckDuckGo,
            ..Default::default()
        }));
    let tool = WebSearchV2Tool::new(backend, "duckduckgo");

    let outcome = tool
        .execute(
            &ctx,
            json!({ "query": "rust programming language", "max_results": 3 }),
        )
        .await;
    assert!(!outcome.is_error, "{}", outcome.content);
    assert!(
        outcome.content.contains("1."),
        "expected numbered results:\n{}",
        outcome.content
    );
    println!(
        "--- web_search_v2 tool output ---\n{}\n------------------------------",
        outcome.content
    );
}
