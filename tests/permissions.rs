use std::fs;

use hilo::app::App;
use hilo::config::Config;
use hilo::tools::Risk;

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
fn persistent_permission_rules_save_load_and_revoke() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(
        Some(project.canonicalize().unwrap()),
        Some(config_path.clone()),
        None,
    )
    .unwrap();
    assert!(app.persistent_permission_list().is_empty());

    app.persist_permission_rule("bash", Risk::Shell).unwrap();
    app.persist_permission_rule("write", Risk::RepositoryWrite)
        .unwrap();
    assert_eq!(
        app.persistent_permission_list(),
        vec![
            ("bash".into(), Risk::Shell),
            ("write".into(), Risk::RepositoryWrite),
        ]
    );
    let saved = Config::from_file(&config_path).unwrap();
    assert_eq!(saved.permissions.rules.len(), 2);
    assert_eq!(saved.permissions.rules[0].tool, "bash");
    assert_eq!(saved.permissions.rules[0].risk, Risk::Shell);

    // A fresh process loads the saved rules from configuration.
    let restarted = App::bootstrap(
        Some(project.canonicalize().unwrap()),
        Some(config_path.clone()),
        None,
    )
    .unwrap();
    assert_eq!(
        restarted.persistent_permission_list(),
        vec![
            ("bash".into(), Risk::Shell),
            ("write".into(), Risk::RepositoryWrite),
        ]
    );

    assert!(
        restarted
            .revoke_persistent_permission_rule("bash", Risk::Shell)
            .unwrap()
    );
    assert!(
        !restarted
            .revoke_persistent_permission_rule("bash", Risk::Shell)
            .unwrap()
    );
    assert_eq!(
        restarted.persistent_permission_list(),
        vec![("write".into(), Risk::RepositoryWrite)]
    );
    let saved = Config::from_file(&config_path).unwrap();
    assert_eq!(saved.permissions.rules.len(), 1);
    assert_eq!(saved.permissions.rules[0].tool, "write");

    restarted.clear_persistent_permission_rules().unwrap();
    assert!(restarted.persistent_permission_list().is_empty());
    let saved = Config::from_file(&config_path).unwrap();
    assert!(saved.permissions.rules.is_empty());
}
