use std::path::{Path, PathBuf};

/// Project-level resources discovered from trusted, non-executable files.
#[derive(Debug, Clone, Default)]
pub struct ProjectResources {
    pub instructions: Option<String>,
    pub sources: Vec<PathBuf>,
    pub skills: Vec<Skill>,
}

/// A discovered Agent Skill. Full instructions stay out of the prompt until
/// explicitly invoked; only this short metadata is advertised to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub disable_model_invocation: bool,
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

    resources.skills = discover_skills(project_dir);
    if !resources.skills.is_empty() {
        let mut catalog =
            String::from("Available skills (read the listed SKILL.md when relevant):");
        for skill in resources
            .skills
            .iter()
            .filter(|skill| !skill.disable_model_invocation)
        {
            catalog.push_str(&format!(
                "\n- {}: {} ({})",
                skill.name,
                skill.description,
                skill.path.display()
            ));
        }
        if resources
            .skills
            .iter()
            .any(|skill| !skill.disable_model_invocation)
        {
            sections.push(catalog);
        }
    }
    if !sections.is_empty() {
        resources.instructions = Some(sections.join("\n\n"));
    }
    resources
}

fn discover_skills(project_dir: &Path) -> Vec<Skill> {
    let mut roots = Vec::new();
    // Match the portable Agent Skills layout in project/ancestor directories.
    let mut current = Some(project_dir);
    while let Some(dir) = current {
        roots.push(dir.join(".agents/skills"));
        roots.push(dir.join(".hilo/skills"));
        if dir.join(".git").exists() {
            break;
        }
        current = dir.parent();
    }
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".agents/skills"));
        roots.push(home.join(".config/hilo/skills"));
    }

    let mut skills = Vec::new();
    let mut seen_paths = std::collections::HashSet::new();
    for root in roots {
        let mut pending = vec![root];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries.into_iter().rev() {
                let path = entry.path();
                let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if metadata.file_type().is_symlink() {
                    continue;
                }
                if metadata.is_dir() {
                    pending.push(path);
                } else if path.file_name().is_some_and(|name| name == "SKILL.md")
                    && let Ok(canonical) = path.canonicalize()
                    && seen_paths.insert(canonical.clone())
                    && let Some(skill) = parse_skill(&canonical)
                {
                    if skills
                        .iter()
                        .any(|existing: &Skill| existing.name == skill.name)
                    {
                        tracing::warn!(name = %skill.name, path = %canonical.display(), "duplicate skill name; keeping the first discovered skill");
                    } else {
                        skills.push(skill);
                    }
                }
            }
        }
    }
    skills
}

fn parse_skill(path: &Path) -> Option<Skill> {
    let content = std::fs::read_to_string(path).ok()?;
    let mut lines = content.lines();
    if lines.next()?.trim() != "---" {
        tracing::warn!(path = %path.display(), "skill is missing YAML frontmatter");
        return None;
    }
    let mut name = None;
    let mut description = None;
    let mut disable_model_invocation = false;
    let mut closed = false;
    for line in lines {
        let line = line.trim();
        if line == "---" {
            closed = true;
            break;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().trim_matches(['"', '\'']);
        match key.trim() {
            "name" => name = Some(value.to_string()),
            "description" => description = Some(value.to_string()),
            "disable-model-invocation" => disable_model_invocation = value == "true",
            _ => {}
        }
    }
    if !closed {
        tracing::warn!(path = %path.display(), "skill frontmatter is not closed");
        return None;
    }
    let name = name.filter(|name| valid_skill_name(name));
    let description = description.filter(|value| !value.is_empty() && value.len() <= 1024);
    match (name, description) {
        (Some(name), Some(description)) => Some(Skill {
            name,
            description,
            path: path.to_path_buf(),
            disable_model_invocation,
        }),
        _ => {
            tracing::warn!(path = %path.display(), "skill needs a valid name and description");
            None
        }
    }
}

fn valid_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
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
    fn missing_instructions_contribute_no_project_sources() {
        let dir = tempfile::tempdir().unwrap();
        let resources = load(dir.path());
        assert!(resources.sources.is_empty());
        assert!(
            !resources
                .instructions
                .as_deref()
                .unwrap_or("")
                .contains("AGENTS.md")
        );
    }
}
