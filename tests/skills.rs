use std::fs;

use hilo::app::App;

#[test]
fn skills_command_expands_named_skills_and_keeps_legacy_colon_alias() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let skill_dir = project.join(".agents/skills/rust-review");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: rust-review\ndescription: Review Rust changes.\n---\n\nCheck error handling first.\n",
    )
    .unwrap();
    let project = project.canonicalize().unwrap();
    let app = App::bootstrap(Some(project), Some(dir.path().join("config.toml")), None).unwrap();

    let expanded = app
        .expand_skill_command("/skills rust-review inspect the diff")
        .unwrap();
    assert!(expanded.contains("Check error handling first."));
    assert!(expanded.contains("inspect the diff"));

    let without_request = app.expand_skill_command("/skills rust-review").unwrap();
    assert!(without_request.contains("Check error handling first."));
    assert!(!without_request.contains("User request:"));

    let legacy = app
        .expand_skill_command("/skill:rust-review inspect the diff")
        .unwrap();
    assert!(legacy.contains("Check error handling first."));

    let error = app.expand_skill_command("/skills missing").unwrap_err();
    assert!(error.to_string().contains("unknown skill 'missing'"));
}
