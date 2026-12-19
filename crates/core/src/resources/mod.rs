use std::path::{Path, PathBuf};

/// Project-level resources discovered from trusted, non-executable files.
#[derive(Debug, Clone, Default)]
pub struct ProjectResources {
    pub instructions: Option<String>,
    pub sources: Vec<PathBuf>,
}

/// Candidate project instruction files, in precedence order.
const INSTRUCTION_FILES: &[&str] = &["AGENTS.md", ".hilo/AGENTS.md"];

/// Load project instructions. Executable resources are intentionally not
/// loaded; only documented instruction files are read.
pub fn load(project_dir: &Path) -> ProjectResources {
    let mut resources = ProjectResources::default();
    let mut sections = Vec::new();

    for relative in INSTRUCTION_FILES {
        let path = project_dir.join(relative);
        if !path.is_file() {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(content) if !content.trim().is_empty() => {
                sections.push(format!("<!-- {relative} -->\n{}", content.trim_end()));
                resources.sources.push(path);
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "cannot read project instructions");
            }
        }
    }

    if !sections.is_empty() {
        resources.instructions = Some(sections.join("\n\n"));
    }
    resources
}

/// The reserved project-local resource directory (skills/prompts/extensions later).
pub fn project_config_dir(project_dir: &Path) -> PathBuf {
    project_dir.join(".hilo")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_agents_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "Use tabs.").unwrap();
        let resources = load(dir.path());
        assert!(resources.instructions.unwrap().contains("Use tabs."));
        assert_eq!(resources.sources.len(), 1);
    }

    #[test]
    fn missing_instructions_are_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).instructions.is_none());
    }
}
