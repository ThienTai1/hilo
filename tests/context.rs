use std::fs;

use hilo::app::App;

fn bootstrap(project: &std::path::Path, config_dir: &std::path::Path) -> App {
    let project = project.canonicalize().unwrap();
    App::bootstrap(Some(project), Some(config_dir.join("config.toml")), None).unwrap()
}

#[test]
fn init_creates_starter_agents_md_once_and_reloads_resources() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
    let app = bootstrap(&project, dir.path());
    assert!(
        !app.resources()
            .instructions
            .as_deref()
            .unwrap_or("")
            .contains("Guidance for coding agents working in this repository.")
    );

    let path = app.init_project_instructions().unwrap();
    assert_eq!(path, project.canonicalize().unwrap().join("AGENTS.md"));
    let content = fs::read_to_string(&path).unwrap();
    assert!(content.starts_with("# AGENTS.md"));
    assert!(content.contains("Rust"));
    assert!(content.contains("cargo test --workspace"));
    assert!(
        app.resources()
            .instructions
            .as_deref()
            .unwrap()
            .contains("# AGENTS.md")
    );

    fs::write(&path, "Keep my custom instructions.\n").unwrap();
    let error = app.init_project_instructions().unwrap_err();
    assert!(error.to_string().contains("already exists"));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "Keep my custom instructions.\n"
    );
}

#[test]
fn pin_and_unpin_reload_pinned_file_contents() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join("src/lib.rs"), "pub fn pinned() {}\n").unwrap();
    let app = bootstrap(&project, dir.path());
    assert!(
        !app.resources()
            .instructions
            .as_deref()
            .unwrap_or("")
            .contains("pub fn pinned")
    );

    let message = app.pin_project_file("src/lib.rs").unwrap();
    assert_eq!(message, "pinned src/lib.rs");
    let instructions = app.resources().instructions.unwrap();
    assert!(instructions.contains("Pinned project files"));
    assert!(instructions.contains("pub fn pinned"));
    assert_eq!(
        fs::read_to_string(project.join(".hilo/pinned")).unwrap(),
        "src/lib.rs\n"
    );

    assert_eq!(
        app.pin_project_file("./src/lib.rs").unwrap(),
        "src/lib.rs is already pinned"
    );

    let message = app.unpin_project_file("src/lib.rs").unwrap();
    assert_eq!(message, "unpinned src/lib.rs");
    assert!(
        !app.resources()
            .instructions
            .as_deref()
            .unwrap_or("")
            .contains("pub fn pinned")
    );
    assert_eq!(
        fs::read_to_string(project.join(".hilo/pinned")).unwrap(),
        ""
    );
    assert_eq!(
        app.unpin_project_file("src/lib.rs").unwrap(),
        "src/lib.rs was not pinned"
    );
}

#[test]
fn pin_rejects_missing_and_outside_repository_files() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(dir.path().join("outside.txt"), "secret\n").unwrap();
    let app = bootstrap(&project, dir.path());

    let missing = app.pin_project_file("missing.txt").unwrap_err();
    assert!(missing.to_string().contains("cannot resolve"));
    let escape = app.pin_project_file("../outside.txt").unwrap_err();
    assert!(escape.to_string().contains("escapes"));
    let absolute_outside = app
        .pin_project_file(dir.path().join("outside.txt").to_str().unwrap())
        .unwrap_err();
    assert!(absolute_outside.to_string().contains("escapes"));
    assert!(!project.join(".hilo/pinned").exists());
}

#[test]
fn hierarchical_instructions_and_project_memory_are_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let child = repo.join("apps/web");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::write(repo.join("AGENTS.md"), "Parent rule.\n").unwrap();
    fs::write(child.join("HILO.md"), "Remember the API shape.\n").unwrap();
    let app = bootstrap(&child, dir.path());

    let instructions = app.resources().instructions.unwrap();
    let parent = instructions.find("Parent rule.").unwrap();
    let memory = instructions.find("Remember the API shape.").unwrap();
    assert!(parent < memory);
    assert!(instructions.contains("project memory"));
    assert!(instructions.contains("HILO.md (project memory)"));
}
