use std::fs;

use hilo::{app::App, config::Config};

fn write_config(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("config.toml");
    let sessions = dir.join("sessions");
    fs::write(
        &path,
        format!(
            r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
thinking = false

[[endpoints]]
name = "cloud"
provider = "openai"
base_url = "https://api.example.com/v1"
model = "gpt-test"
api_key_env = "HILO_TEST_KEY"
thinking = false

[runtime]
max_tool_iterations = 5
max_turn_secs = 120
tool_timeout_secs = 30
max_tool_output_bytes = 2000
read_limit_lines = 100
approval_timeout_secs = 60

[permissions]
allow_repo_reads = true
allow_repo_writes = true
allow_outside_repo = false
auto_approve_shell = false
auto_approve_destructive = false

[storage]
sessions_dir = "{}"
"#,
            sessions.display()
        ),
    )
    .unwrap();
    path
}

#[test]
fn switches_session_endpoint_and_persists_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(Some(project), Some(config_path), Some("local".into())).unwrap();

    let mut session = app.new_session().unwrap();
    assert_eq!(session.meta.endpoint, "local");
    assert_eq!(session.meta.model, "qwen2.5");
    assert_eq!(app.endpoints().len(), 2);

    let switched = app.switch_endpoint(&mut session, "cloud").unwrap();
    assert_eq!(switched.name, "cloud");
    assert_eq!(switched.model, "gpt-test");
    assert_eq!(session.meta.endpoint, "cloud");
    assert_eq!(session.meta.model, "gpt-test");

    let reloaded = app.store.load(&session.meta.id).unwrap();
    assert_eq!(reloaded.meta.endpoint, "cloud");
    assert_eq!(reloaded.meta.model, "gpt-test");

    assert!(app.switch_endpoint(&mut session, "missing").is_err());
}

#[test]
fn saves_editable_settings_for_the_active_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(
        Some(project),
        Some(config_path.clone()),
        Some("local".into()),
    )
    .unwrap();

    let mut settings = app.settings("local");
    settings.thinking = true;
    settings.max_turn_secs = 42;
    settings.auto_approve_shell = true;
    settings.read_limit_lines = 7;

    let written = app.save_settings("local", &settings).unwrap();
    assert_eq!(written, config_path);

    let reloaded = Config::from_file(&config_path).unwrap();
    let endpoint = reloaded.endpoint("local").unwrap();
    assert!(endpoint.thinking);
    assert_eq!(reloaded.runtime.max_turn_secs, 42);
    assert_eq!(reloaded.runtime.read_limit_lines, 7);
    assert!(reloaded.permissions.auto_approve_shell);

    // The in-memory runtime and provider registry follow the saved config.
    assert_eq!(app.settings("local").max_turn_secs, 42);
    assert!(app.endpoint("local").unwrap().thinking);
    assert_eq!(app.endpoints().len(), 2);
}

#[test]
fn rejects_invalid_runtime_values_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(
        Some(project),
        Some(config_path.clone()),
        Some("local".into()),
    )
    .unwrap();

    let before = fs::read_to_string(&config_path).unwrap();
    let mut settings = app.settings("local");
    settings.max_tool_iterations = 0;
    assert!(app.save_settings("local", &settings).is_err());
    assert_eq!(fs::read_to_string(&config_path).unwrap(), before);
}
