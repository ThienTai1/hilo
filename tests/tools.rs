use std::path::Path;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use hilo::{
    config::RuntimeConfig,
    tools::{Risk, Tool, ToolContext, WebSearchTool, default_registry},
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
