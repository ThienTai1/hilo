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
    settings.tool_mode = hilo_core::config::ToolMode::Code;
    settings.theme = hilo_core::config::Theme::Custom;
    settings.custom_theme.base = hilo_core::config::Theme::Light;
    settings.custom_theme.set(
        hilo_core::config::ThemeColorKey::Accent,
        Some("#ff8700".into()),
    );
    settings.show_reasoning = true;
    settings.show_context_usage = false;
    settings.auto_scroll = false;

    let written = app.save_settings("local", &settings).unwrap();
    assert_eq!(written, config_path);

    let reloaded = Config::from_file(&config_path).unwrap();
    let endpoint = reloaded.endpoint("local").unwrap();
    assert!(endpoint.thinking);
    assert_eq!(reloaded.runtime.max_turn_secs, 42);
    assert_eq!(reloaded.runtime.read_limit_lines, 7);
    assert!(reloaded.permissions.auto_approve_shell);
    assert_eq!(reloaded.settings.theme, hilo_core::config::Theme::Custom);
    assert_eq!(
        reloaded.settings.custom_theme.base,
        hilo_core::config::Theme::Light
    );
    assert_eq!(
        reloaded
            .settings
            .custom_theme
            .get(hilo_core::config::ThemeColorKey::Accent),
        Some("#ff8700")
    );
    assert!(reloaded.settings.show_reasoning);
    assert!(!reloaded.settings.show_context_usage);
    assert!(!reloaded.settings.auto_scroll);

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
    settings.tool_timeout_secs = 0;
    assert!(app.save_settings("local", &settings).is_err());
    assert_eq!(fs::read_to_string(&config_path).unwrap(), before);
}

#[test]
fn saves_zero_turn_caps_as_unlimited() {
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
    settings.max_tool_iterations = 0;
    settings.max_turn_secs = 0;
    app.save_settings("local", &settings).unwrap();

    let reloaded = Config::from_file(&config_path).unwrap();
    assert_eq!(reloaded.runtime.max_tool_iterations, 0);
    assert_eq!(reloaded.runtime.max_turn_secs, 0);
}

#[test]
fn saved_settings_and_remembered_model_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());

    {
        let app = App::bootstrap(
            Some(project.clone()),
            Some(config_path.clone()),
            Some("local".into()),
        )
        .unwrap();
        let mut settings = app.settings("local");
        settings.thinking = true;
        settings.max_turn_secs = 77;
        settings.auto_approve_shell = true;
        settings.tool_mode = hilo_core::config::ToolMode::Code;
        settings.theme = hilo_core::config::Theme::HighContrast;
        app.save_settings("local", &settings).unwrap();

        let mut session = app.new_session().unwrap();
        app.switch_endpoint(&mut session, "cloud").unwrap();
        app.select_model(&mut session, "gpt-remembered").unwrap();
    }

    let app = App::bootstrap(Some(project), Some(config_path), None).unwrap();
    assert_eq!(app.endpoint_name, "cloud");
    assert!(app.settings("local").thinking);
    assert_eq!(app.settings("local").max_turn_secs, 77);
    assert!(app.settings("local").auto_approve_shell);
    assert_eq!(
        app.settings("local").tool_mode,
        hilo_core::config::ToolMode::Code
    );
    assert_eq!(
        app.settings("local").theme,
        hilo_core::config::Theme::HighContrast
    );

    let session = app.new_session().unwrap();
    assert_eq!(session.meta.endpoint, "cloud");
    assert_eq!(session.meta.model, "gpt-remembered");
}

#[tokio::test]
async fn connects_to_remote_ollama_device_and_switches_the_session() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let body = r#"{"models":[{"name":"qwen2.5"},{"name":"llama3.2:3b"}]}"#;
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0u8; 2048];
        let read = socket.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(
            request.starts_with("GET /api/tags "),
            "unexpected request: {request}"
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    });

    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = dir.path().join("config.toml");
    let sessions = dir.path().join("sessions");
    fs::write(
        &config_path,
        format!(
            r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"

[[endpoints]]
name = "gpu-box"
provider = "ollama"
base_url = "http://{addr}/"
model = "llama3.2:3b"
timeout_secs = 5

[storage]
sessions_dir = "{}"
"#,
            sessions.display()
        ),
    )
    .unwrap();

    let app = App::bootstrap(Some(project), Some(config_path), None).unwrap();
    assert_eq!(app.endpoint("gpu-box").unwrap().model, "llama3.2:3b");
    let models = app.list_models("gpu-box").await.unwrap();
    assert_eq!(models, vec!["qwen2.5", "llama3.2:3b"]);
    server.await.unwrap();

    let mut session = app.new_session().unwrap();
    assert_eq!(session.meta.endpoint, "local");
    let switched = app.switch_endpoint(&mut session, "gpu-box").unwrap();
    assert_eq!(switched.name, "gpu-box");
    assert_eq!(session.meta.endpoint, "gpu-box");
    assert_eq!(session.meta.model, "llama3.2:3b");
}

#[tokio::test]
async fn tui_settings_can_point_ollama_at_a_remote_ip() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let body = r#"{"models":[{"name":"qwen2.5"},{"name":"remote-model"}]}"#;
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0u8; 2048];
        let read = socket.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(
            request.starts_with("GET /api/tags "),
            "unexpected request: {request}"
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    });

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
    settings.base_url = "ftp://127.0.0.1:11434".into();
    assert!(app.save_settings("local", &settings).is_err());
    assert_eq!(
        app.settings("local").base_url,
        "http://localhost:11434",
        "failed validation must not alter the active endpoint"
    );
    let on_disk = Config::from_file(&config_path).unwrap();
    assert_eq!(
        on_disk.endpoint("local").unwrap().base_url,
        "http://localhost:11434"
    );

    settings.base_url = format!("127.0.0.1:{}", addr.port());
    app.save_settings("local", &settings).unwrap();
    let normalized = format!("http://127.0.0.1:{}", addr.port());
    assert_eq!(app.settings("local").base_url, normalized);
    let reloaded = Config::from_file(&config_path).unwrap();
    assert_eq!(reloaded.endpoint("local").unwrap().base_url, normalized);
    assert_eq!(
        app.list_models("local").await.unwrap(),
        vec!["qwen2.5", "remote-model"]
    );
    server.await.unwrap();
}

#[test]
fn reload_resources_rescans_instruction_files_and_skills() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let project = project.canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(
        Some(project.clone()),
        Some(config_path),
        Some("local".into()),
    )
    .unwrap();

    let initial = app.resources();
    assert!(
        !initial
            .instructions
            .as_deref()
            .unwrap_or("")
            .contains("Use tabs.")
    );
    assert!(
        !initial
            .skills
            .iter()
            .any(|skill| skill.name == "reload-demo")
    );

    fs::write(project.join("AGENTS.md"), "Use tabs.").unwrap();
    let skill_dir = project.join(".agents/skills/reload-demo");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: reload-demo\ndescription: Reloaded from disk.\n---\n\nDo it.\n",
    )
    .unwrap();

    let reloaded = app.reload_resources();
    assert!(
        reloaded
            .instructions
            .as_deref()
            .unwrap()
            .contains("Use tabs.")
    );
    assert_eq!(reloaded.sources, vec![project.join("AGENTS.md")]);
    assert!(reloaded.skills.iter().any(|skill| {
        skill.name == "reload-demo" && skill.description == "Reloaded from disk."
    }));
    assert!(app.resources().instructions.unwrap().contains("Use tabs."));

    fs::write(project.join("AGENTS.md"), "Use spaces now.").unwrap();
    fs::remove_dir_all(&skill_dir).unwrap();
    let reloaded = app.reload_resources();
    assert!(
        reloaded
            .instructions
            .as_deref()
            .unwrap()
            .contains("Use spaces now.")
    );
    assert!(
        !reloaded
            .instructions
            .as_deref()
            .unwrap()
            .contains("Use tabs.")
    );
    assert!(
        !reloaded
            .skills
            .iter()
            .any(|skill| skill.name == "reload-demo")
    );
}
