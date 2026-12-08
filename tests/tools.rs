use std::path::Path;

use serde_json::json;

use hilo::{
    config::RuntimeConfig,
    tools::{ToolContext, default_registry},
};

fn context(root: &Path) -> ToolContext {
    ToolContext::new(root.canonicalize().unwrap(), &RuntimeConfig::default())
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

    let listed = tools.execute(&ctx, "ls", json!({})).await;
    assert!(listed.content.contains("notes.txt"));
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
async fn grep_and_find_scan_repository_files() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let tools = default_registry();

    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/main.rs"),
        "fn main() { /* needle */ }\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("README.md"), "needle in docs\n").unwrap();

    let grep = tools
        .execute(
            &ctx,
            "grep",
            json!({ "pattern": "needle", "include": "*.rs" }),
        )
        .await;
    assert!(!grep.is_error);
    assert!(grep.content.contains("src/main.rs"));
    assert!(!grep.content.contains("README.md"));

    let find = tools
        .execute(&ctx, "find", json!({ "pattern": "**/*.rs" }))
        .await;
    assert!(!find.is_error);
    assert!(find.content.contains("src/main.rs"));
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
