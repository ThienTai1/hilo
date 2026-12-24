use std::fs;

use serde_json::json;

use hilo::{
    config::{Config, RuntimeConfig, ShellSandboxMode},
    sandbox::prepare_shell,
    tools::{Tool, ToolContext, bash::BashTool},
};

fn repo_runtime() -> RuntimeConfig {
    RuntimeConfig {
        shell_sandbox: ShellSandboxMode::Repo,
        ..RuntimeConfig::default()
    }
}

#[test]
fn config_parses_repo_shell_sandbox_and_defaults_off() {
    assert_eq!(
        RuntimeConfig::default().shell_sandbox,
        ShellSandboxMode::Off
    );

    let config: Config = toml::from_str(
        r#"
[runtime]
shell_sandbox = "repo"
"#,
    )
    .unwrap();
    assert_eq!(config.runtime.shell_sandbox, ShellSandboxMode::Repo);
    assert_eq!(
        ShellSandboxMode::parse("repo-only"),
        Some(ShellSandboxMode::Repo)
    );
    assert_eq!(ShellSandboxMode::parse("off"), Some(ShellSandboxMode::Off));
    assert_eq!(ShellSandboxMode::parse("nonsense"), None);
}

#[tokio::test]
async fn repo_sandbox_allows_repo_writes_and_blocks_writes_outside() {
    let project = tempfile::tempdir().unwrap();
    let runtime = repo_runtime();
    let ctx = ToolContext::new(project.path().to_path_buf(), &runtime);

    // On platforms/kernels where no backend is available, the tool fails
    // closed with a clear error; skip the behavioral assertion there.
    if prepare_shell(&ctx.working_dir, "true", ShellSandboxMode::Repo).is_err() {
        return;
    }

    let tool = BashTool;
    let inside = tool
        .execute(&ctx, json!({ "command": "echo ok > inside.txt" }))
        .await;
    assert!(!inside.is_error, "{}", inside.content);
    assert!(inside.content.contains("[sandbox: repo-only]"));
    assert_eq!(
        fs::read_to_string(project.path().join("inside.txt")).unwrap(),
        "ok\n"
    );

    let home = std::env::var_os("HOME").expect("HOME is set");
    let outside = tempfile::tempdir_in(home).unwrap();
    let target = outside.path().join("blocked.txt");
    let blocked = tool
        .execute(
            &ctx,
            json!({ "command": format!("echo nope > '{}'", target.display()) }),
        )
        .await;
    assert!(
        blocked.is_error,
        "write outside repo should fail: {}",
        blocked.content
    );
    assert!(!target.exists(), "sandbox must prevent outside writes");
}

#[tokio::test]
async fn off_mode_keeps_normal_shell_behavior() {
    let project = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new(project.path().to_path_buf(), &RuntimeConfig::default());
    let tool = BashTool;
    let result = tool
        .execute(&ctx, json!({ "command": "echo hi > normal.txt" }))
        .await;
    assert!(!result.is_error, "{}", result.content);
    assert!(!result.content.contains("[sandbox: repo-only]"));
    assert_eq!(
        fs::read_to_string(project.path().join("normal.txt")).unwrap(),
        "hi\n"
    );
}
