use std::fs;

use hilo::{app::App, provider::ToolCall, session::EntryKind};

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

[[endpoints]]
name = "cloud"
provider = "openai"
base_url = "https://api.example.com/v1"
model = "gpt-test"
api_key_env = "HILO_TEST_KEY"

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
fn renames_and_resumes_by_unique_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(Some(project), Some(config_path), None).unwrap();

    let mut session = app.new_session().unwrap();
    app.rename_session(&mut session, Some("  Fix   login  bug "))
        .unwrap();
    assert_eq!(session.meta.title.as_deref(), Some("Fix login bug"));

    let prefix = session.meta.id[..8].to_string();
    let resumed = app.resume_session(&prefix).unwrap();
    assert_eq!(resumed.meta.id, session.meta.id);
    assert_eq!(resumed.meta.title.as_deref(), Some("Fix login bug"));

    app.rename_session(&mut session, None).unwrap();
    let cleared = app.load_session(&session.meta.id).unwrap();
    assert_eq!(cleared.meta.title, None);
    assert_eq!(cleared.meta.display_name(), session.meta.id[..8]);

    assert!(app.resume_session("does-not-exist").is_err());
}

#[test]
fn exports_and_imports_history_as_a_new_project_session() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(Some(project), Some(config_path), None).unwrap();

    let mut session = app.new_session().unwrap();
    app.rename_session(&mut session, Some("Export me")).unwrap();
    app.store
        .append(
            &mut session,
            EntryKind::User {
                content: "hello".into(),
            },
        )
        .unwrap();
    app.store
        .append(
            &mut session,
            EntryKind::Assistant {
                content: "hi there".into(),
                tool_calls: Vec::new(),
            },
        )
        .unwrap();

    let export_path = dir.path().join("exported.json");
    let written = app.export_session(&session, &export_path).unwrap();
    assert_eq!(written, export_path);
    assert!(export_path.exists());

    let imported = app.import_session(&export_path).unwrap();
    assert_ne!(imported.meta.id, session.meta.id);
    assert_eq!(imported.meta.project_dir, app.project_dir);
    assert_eq!(imported.meta.title.as_deref(), Some("Export me"));
    assert_eq!(imported.meta.endpoint, session.meta.endpoint);
    assert_eq!(imported.meta.model, session.meta.model);
    assert_eq!(imported.entries.len(), 2);

    let loaded = app.load_session(&imported.meta.id).unwrap();
    assert_eq!(loaded.entries.len(), 2);
    assert_eq!(loaded.meta.title.as_deref(), Some("Export me"));
}

#[test]
fn rejects_unsupported_export_versions() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(Some(project), Some(config_path), None).unwrap();

    let session = app.new_session().unwrap();
    let export_path = dir.path().join("archive.json");
    app.export_session(&session, &export_path).unwrap();
    let mut archive: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&export_path).unwrap()).unwrap();
    archive["version"] = serde_json::json!(999);
    let bad_path = dir.path().join("bad.json");
    fs::write(&bad_path, serde_json::to_string(&archive).unwrap()).unwrap();

    assert!(app.import_session(&bad_path).is_err());
}

#[test]
fn deletes_sessions_by_prefix_and_removes_files() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(Some(project), Some(config_path), None).unwrap();

    let session = app.new_session().unwrap();
    let id = session.meta.id.clone();
    let prefix = id[..8].to_string();
    let sessions_dir = dir.path().join("sessions");
    assert!(sessions_dir.join(format!("{id}.json")).exists());
    assert!(sessions_dir.join(format!("{id}.jsonl")).exists());

    let deleted = app.delete_session(&prefix).unwrap();
    assert_eq!(deleted.id, id);
    assert!(!sessions_dir.join(format!("{id}.json")).exists());
    assert!(!sessions_dir.join(format!("{id}.jsonl")).exists());
    assert!(app.resume_session(&id).is_err());
    assert!(app.delete_session(&id).is_err());
}

#[test]
fn forks_history_into_a_new_session_and_leaves_source_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(Some(project), Some(config_path), None).unwrap();

    let mut source = app.new_session().unwrap();
    app.rename_session(&mut source, Some("Original")).unwrap();
    app.store
        .append(
            &mut source,
            EntryKind::User {
                content: "question".into(),
            },
        )
        .unwrap();
    app.store
        .append(
            &mut source,
            EntryKind::Assistant {
                content: "answer".into(),
                tool_calls: Vec::new(),
            },
        )
        .unwrap();

    let forked = app.fork_session(&source, None).unwrap();
    assert_ne!(forked.meta.id, source.meta.id);
    assert_eq!(
        forked.meta.parent_session_id.as_deref(),
        Some(source.meta.id.as_str())
    );
    assert_eq!(forked.meta.title.as_deref(), Some("Original (fork)"));
    assert_eq!(forked.meta.endpoint, source.meta.endpoint);
    assert_eq!(forked.meta.model, source.meta.model);
    assert_eq!(forked.entries.len(), 2);
    assert_eq!(forked.entries[0].id, source.entries[0].id);

    let mut continued = forked.clone();
    app.store
        .append(
            &mut continued,
            EntryKind::User {
                content: "follow up".into(),
            },
        )
        .unwrap();

    let reloaded_source = app.load_session(&source.meta.id).unwrap();
    assert_eq!(reloaded_source.entries.len(), 2);
    assert_eq!(reloaded_source.meta.parent_session_id, None);
    let reloaded_fork = app.load_session(&forked.meta.id).unwrap();
    assert_eq!(reloaded_fork.entries.len(), 3);

    let named = app.fork_session(&source, Some("  Experiment  ")).unwrap();
    assert_eq!(named.meta.title.as_deref(), Some("Experiment"));

    let export = dir.path().join("fork.json");
    app.export_session(&forked, &export).unwrap();
    let imported = app.import_session(&export).unwrap();
    assert_eq!(imported.meta.parent_session_id, None);
    assert_eq!(imported.entries.len(), 2);
}

#[test]
fn rejects_forking_a_session_from_another_project() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(Some(project), Some(config_path), None).unwrap();

    let foreign = app
        .store
        .create(dir.path().join("other-project"), "local", "qwen2.5")
        .unwrap();
    assert!(app.fork_session(&foreign, None).is_err());
}

#[test]
fn forks_at_a_specific_message_and_keeps_tool_pairs_whole() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config_path = write_config(dir.path());
    let app = App::bootstrap(Some(project), Some(config_path), None).unwrap();

    let mut source = app.new_session().unwrap();
    app.rename_session(&mut source, Some("Original")).unwrap();
    app.store
        .append(
            &mut source,
            EntryKind::User {
                content: "question".into(),
            },
        )
        .unwrap();
    app.store
        .append(
            &mut source,
            EntryKind::Assistant {
                content: String::new(),
                tool_calls: vec![ToolCall {
                    id: "call_1".into(),
                    name: "read".into(),
                    arguments: serde_json::json!({ "path": "a.rs" }),
                }],
            },
        )
        .unwrap();
    app.store
        .append(
            &mut source,
            EntryKind::ToolResult {
                tool_call_id: "call_1".into(),
                tool_name: "read".into(),
                content: "body".into(),
                is_error: false,
            },
        )
        .unwrap();
    app.store
        .append(
            &mut source,
            EntryKind::Assistant {
                content: "answer".into(),
                tool_calls: Vec::new(),
            },
        )
        .unwrap();

    // Selecting the tool-call assistant entry includes its tool result.
    let at_tool = app.fork_session_at(&source, 1, None).unwrap();
    assert_ne!(at_tool.meta.id, source.meta.id);
    assert_eq!(at_tool.meta.title.as_deref(), Some("Original (fork)"));
    assert_eq!(at_tool.entries.len(), 3);
    assert!(matches!(
        at_tool.entries[2].kind,
        EntryKind::ToolResult { ref tool_call_id, .. } if tool_call_id == "call_1"
    ));

    let early = app
        .fork_session_at(&source, 0, Some("  early branch  "))
        .unwrap();
    assert_eq!(early.meta.title.as_deref(), Some("early branch"));
    assert_eq!(early.entries.len(), 1);

    assert!(app.fork_session_at(&source, 4, None).is_err());
    assert_eq!(app.load_session(&source.meta.id).unwrap().entries.len(), 4);
}

#[test]
fn rename_session_by_id_updates_metadata_without_resuming() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config = write_config(dir.path());
    let app = App::bootstrap(Some(project), Some(config), None).unwrap();
    let session = app.new_session().unwrap();
    let updated = app
        .rename_session_by_id(&session.meta.id, Some("  Picker   rename "))
        .unwrap();
    assert_eq!(updated.title.as_deref(), Some("Picker rename"));
    let loaded = app.load_session(&session.meta.id).unwrap();
    assert_eq!(loaded.meta.title.as_deref(), Some("Picker rename"));

    let cleared = app.rename_session_by_id(&session.meta.id, None).unwrap();
    assert!(cleared.title.is_none());

    let missing = app.rename_session_by_id("nope", Some("x"));
    assert!(missing.is_err());
}

#[test]
fn searches_saved_session_contents_with_snippets_and_counts() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let config = write_config(dir.path());
    let app = App::bootstrap(Some(project.clone()), Some(config), None).unwrap();

    let mut matching = app.new_session().unwrap();
    app.store
        .append(
            &mut matching,
            EntryKind::User {
                content: "please FIX the login bug".into(),
            },
        )
        .unwrap();
    app.store
        .append(
            &mut matching,
            EntryKind::Assistant {
                content: "I will fix it and add a test for the fix.".into(),
                tool_calls: Vec::new(),
            },
        )
        .unwrap();

    let mut other = app.new_session().unwrap();
    app.store
        .append(
            &mut other,
            EntryKind::User {
                content: "unrelated work".into(),
            },
        )
        .unwrap();

    let mut elsewhere = app
        .store
        .create(
            std::path::PathBuf::from("/other-project"),
            "local",
            "qwen2.5",
        )
        .unwrap();
    app.store
        .append(
            &mut elsewhere,
            EntryKind::User {
                content: "fix in another project".into(),
            },
        )
        .unwrap();

    let hits = app.search_sessions("fIx").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].meta.id, matching.meta.id);
    assert_eq!(hits[0].matches, 3);
    assert!(hits[0].snippet.to_lowercase().contains("fix"));
    assert!(hits[0].snippet.chars().count() <= 80);

    assert!(app.search_sessions("   ").unwrap().is_empty());
    assert!(app.search_sessions("no-such-text").unwrap().is_empty());
}
