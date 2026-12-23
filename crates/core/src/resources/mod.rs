use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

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

/// Instruction files loaded from the project root (in order). `HILO.md` is
/// optional durable project memory and is marked as such in the context.
const INSTRUCTION_FILES: &[(&str, bool)] = &[
    ("AGENTS.md", false),
    (".hilo/AGENTS.md", false),
    ("HILO.md", true),
    (".hilo/HILO.md", true),
];

/// Global instruction files loaded before project/ancestor instructions.
const GLOBAL_INSTRUCTION_FILES: &[&str] = &[".hilo/AGENTS.md", ".config/hilo/AGENTS.md"];

const MAX_INSTRUCTION_BYTES: usize = 64 * 1024;
const MAX_NESTED_INSTRUCTIONS: usize = 64;
const MAX_SCANNED_DIRS: usize = 2_000;
const MAX_PINNED_FILES: usize = 8;
const MAX_PINNED_BYTES: usize = 32 * 1024;

/// Load hierarchical instructions, project memory, pinned files, and skills.
///
/// Order of instruction sections: global (`~/.hilo/AGENTS.md`,
/// `~/.config/hilo/AGENTS.md`), ancestors up to the Git root (parents first),
/// the project root (`AGENTS.md`, `.hilo/AGENTS.md`, `HILO.md`,
/// `.hilo/HILO.md`), then nested `AGENTS.md` files sorted by path. Optional
/// pinned repository files listed in `.hilo/pinned` follow. Executable project
/// resources are intentionally not loaded; only documented instruction and
/// text files are read.
pub fn load(project_dir: &Path) -> ProjectResources {
    let project_dir = project_dir
        .canonicalize()
        .unwrap_or_else(|_| project_dir.to_path_buf());
    let mut resources = ProjectResources::default();
    let mut sections = Vec::new();
    let mut seen = HashSet::new();

    if let Some(home) = dirs::home_dir() {
        for relative in GLOBAL_INSTRUCTION_FILES {
            push_instruction_file(
                &home.join(relative),
                &project_dir,
                &mut resources.sources,
                &mut sections,
                &mut seen,
                false,
            );
        }
    }

    let mut ancestors = ancestor_dirs(&project_dir);
    ancestors.reverse();
    for dir in ancestors {
        for relative in ["AGENTS.md", ".hilo/AGENTS.md"] {
            push_instruction_file(
                &dir.join(relative),
                &project_dir,
                &mut resources.sources,
                &mut sections,
                &mut seen,
                false,
            );
        }
    }

    for (relative, memory) in INSTRUCTION_FILES {
        push_instruction_file(
            &project_dir.join(relative),
            &project_dir,
            &mut resources.sources,
            &mut sections,
            &mut seen,
            *memory,
        );
    }

    for path in discover_nested_instructions(&project_dir) {
        push_instruction_file(
            &path,
            &project_dir,
            &mut resources.sources,
            &mut sections,
            &mut seen,
            false,
        );
    }

    load_pinned(&project_dir, &mut resources.sources, &mut sections);

    resources.skills = discover_skills(&project_dir);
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

/// Parent directories above `project_dir` up to (and including) the nearest
/// Git root, or until home/root when there is no Git repository.
fn ancestor_dirs(project_dir: &Path) -> Vec<PathBuf> {
    if project_dir.join(".git").exists() {
        return Vec::new();
    }
    let home = dirs::home_dir();
    let mut dirs = Vec::new();
    let mut current = project_dir.parent();
    while let Some(dir) = current {
        if home.as_deref() == Some(dir) {
            break;
        }
        dirs.push(dir.to_path_buf());
        if dir.join(".git").exists() || dir.join(".git").is_file() {
            break;
        }
        if dir.parent().is_none() {
            break;
        }
        current = dir.parent();
    }
    dirs
}

/// Find nested `AGENTS.md` files inside the project, skipping build/VCS trees.
fn discover_nested_instructions(project_dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![(project_dir.to_path_buf(), 0usize)];
    let mut scanned = 0usize;
    while let Some((dir, depth)) = pending.pop() {
        if scanned >= MAX_SCANNED_DIRS || depth > 8 {
            continue;
        }
        scanned += 1;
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
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if matches!(
                    name.as_ref(),
                    ".git"
                        | ".hg"
                        | ".svn"
                        | "target"
                        | "node_modules"
                        | "vendor"
                        | "dist"
                        | "build"
                        | ".venv"
                        | "venv"
                        | "coverage"
                ) {
                    continue;
                }
                pending.push((path, depth + 1));
            } else if metadata.is_file()
                && entry.file_name() == "AGENTS.md"
                && path != project_dir.join("AGENTS.md")
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found.truncate(MAX_NESTED_INSTRUCTIONS);
    found
}

fn push_instruction_file(
    path: &Path,
    project_dir: &Path,
    sources: &mut Vec<PathBuf>,
    sections: &mut Vec<String>,
    seen: &mut HashSet<PathBuf>,
    memory: bool,
) {
    if !path.is_file() {
        return;
    }
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !seen.insert(canonical.clone()) {
        return;
    }
    let label = display_source(&canonical, project_dir);
    let is_memory = memory || path.file_name().is_some_and(|name| name == "HILO.md");
    match std::fs::read_to_string(&canonical) {
        Ok(content) if !content.trim().is_empty() => {
            let content = truncate_instruction(content.trim_end(), MAX_INSTRUCTION_BYTES);
            let header = if is_memory {
                format!("<!-- {label} (project memory) -->")
            } else {
                format!("<!-- {label} -->")
            };
            sections.push(format!("{header}\n{content}"));
            sources.push(canonical);
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(path = %canonical.display(), %error, "cannot read project instructions");
        }
    }
}

fn load_pinned(project_dir: &Path, sources: &mut Vec<PathBuf>, sections: &mut Vec<String>) {
    let list_path = project_dir.join(".hilo").join("pinned");
    let raw = match std::fs::read_to_string(&list_path) {
        Ok(raw) => raw,
        Err(_) => return,
    };
    let mut pinned_sections = Vec::new();
    let mut seen = HashSet::new();
    for line in raw.lines() {
        if pinned_sections.len() >= MAX_PINNED_FILES {
            break;
        }
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Ok(relative) = safe_relative(line) else {
            tracing::warn!(path = line, "ignoring unsafe path in .hilo/pinned");
            continue;
        };
        let path = project_dir.join(&relative);
        let Ok(canonical) = path.canonicalize() else {
            tracing::warn!(path = %path.display(), "ignoring missing pinned file");
            continue;
        };
        if !canonical.starts_with(project_dir) || !seen.insert(canonical.clone()) {
            continue;
        }
        let Ok(metadata) = std::fs::metadata(&canonical) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&canonical) else {
            tracing::warn!(path = %canonical.display(), "ignoring non-text pinned file");
            continue;
        };
        let label = relative.to_string_lossy().replace('\\', "/");
        let content = truncate_instruction(content.trim_end(), MAX_PINNED_BYTES);
        pinned_sections.push(format!("<!-- pinned: {label} -->\n{content}"));
        sources.push(canonical);
    }
    if !pinned_sections.is_empty() {
        sections.push(format!(
            "Pinned project files (treat as current context):\n\n{}",
            pinned_sections.join("\n\n")
        ));
    }
}

fn safe_relative(raw: &str) -> Result<PathBuf, ()> {
    let path = Path::new(raw);
    if raw.trim().is_empty() || path.is_absolute() {
        return Err(());
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return Err(()),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(());
    }
    Ok(clean)
}

fn display_source(path: &Path, project_dir: &Path) -> String {
    if let Ok(relative) = path.strip_prefix(project_dir) {
        return relative.to_string_lossy().replace('\\', "/");
    }
    if let Some(home) = dirs::home_dir()
        && let Ok(relative) = path.strip_prefix(&home)
    {
        return format!("~/{}", relative.to_string_lossy().replace('\\', "/"));
    }
    path.display().to_string()
}

fn truncate_instruction(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n...[truncated]", &text[..end])
}

/// Build a starter `AGENTS.md` from the files and manifests currently visible
/// in the project. `/init` writes this only when `AGENTS.md` does not exist.
pub fn generate_initial_agents(project_dir: &Path) -> String {
    let info = crate::project::ProjectInfo::detect(project_dir);
    let files = crate::project::list_files(project_dir);
    let mut languages = Vec::new();
    let manifests: Vec<&str> = [
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "go.mod",
        "Makefile",
        "justfile",
    ]
    .into_iter()
    .filter(|manifest| project_dir.join(manifest).is_file())
    .collect();
    let has_extension = |extensions: &[&str]| {
        files.iter().any(|path| {
            let extension = Path::new(path).extension().and_then(|ext| ext.to_str());
            extension.is_some_and(|extension| extensions.contains(&extension))
        })
    };
    if project_dir.join("Cargo.toml").is_file() || has_extension(&["rs"]) {
        languages.push("Rust");
    }
    if project_dir.join("package.json").is_file()
        || has_extension(&["ts", "tsx", "js", "jsx", "mjs", "cjs"])
    {
        languages.push("JavaScript/TypeScript");
    }
    if project_dir.join("pyproject.toml").is_file() || has_extension(&["py"]) {
        languages.push("Python");
    }
    if project_dir.join("go.mod").is_file() || has_extension(&["go"]) {
        languages.push("Go");
    }
    if languages.is_empty() {
        languages.push("not detected");
    }

    let mut layout = Vec::new();
    if let Ok(entries) = std::fs::read_dir(project_dir) {
        let mut names: Vec<_> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if matches!(
                    name.as_str(),
                    ".git" | ".hg" | ".svn" | "target" | "node_modules" | ".DS_Store"
                ) {
                    None
                } else if entry.path().is_dir() {
                    Some(format!("- `{name}/`"))
                } else {
                    Some(format!("- `{name}`"))
                }
            })
            .collect();
        names.sort();
        names.truncate(16);
        layout = names;
    }
    if layout.is_empty() {
        layout.push("- (empty project)".into());
    }

    let mut commands = Vec::new();
    if project_dir.join("Cargo.toml").is_file() {
        commands.push("- Format: `cargo fmt`");
        commands.push("- Check: `cargo check`");
        commands.push("- Lint: `cargo clippy --workspace --all-targets -- -D warnings`");
        commands.push("- Test: `cargo test --workspace`");
    }
    if project_dir.join("package.json").is_file() {
        commands.push("- Test/build: use the scripts defined in `package.json`");
    }
    if project_dir.join("pyproject.toml").is_file() {
        commands.push("- Test: `pytest` (or the configured test runner)");
    }
    if project_dir.join("go.mod").is_file() {
        commands.push("- Test: `go test ./...`");
        commands.push("- Vet: `go vet ./...`");
    }
    if project_dir.join("Makefile").is_file() || project_dir.join("justfile").is_file() {
        commands.push("- Common tasks: use the targets defined in the project task file");
    }
    if commands.is_empty() {
        commands.push("- Add the project's build, lint, and test commands here.");
    }

    format!(
        "# AGENTS.md\n\n\
         Guidance for coding agents working in this repository. Keep this file\n\
         accurate as the project evolves.\n\n\
         ## Project overview\n\n\
         - Name: `{}`\n\
         - Languages: {}\n\
         - Manifests: {}\n\n\
         ## Repository layout\n\n\
         {}\n\n\
         ## Commands\n\n\
         {}\n\n\
         ## Conventions\n\n\
         - Document architecture rules, style conventions, and pitfalls here.\n\
         - Prefer focused changes and run the relevant checks before finishing.\n\
         - Add durable project notes or decisions to `HILO.md`.\n",
        info.name,
        languages.join(", "),
        if manifests.is_empty() {
            "none detected".to_string()
        } else {
            manifests
                .iter()
                .map(|manifest| format!("`{manifest}`"))
                .collect::<Vec<_>>()
                .join(", ")
        },
        layout.join("\n"),
        commands.join("\n"),
    )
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
        assert!(
            !resources
                .sources
                .iter()
                .any(|source| source.starts_with(dir.path().canonicalize().unwrap()))
        );
        assert!(
            !resources
                .instructions
                .as_deref()
                .unwrap_or("")
                .contains("AGENTS.md")
        );
    }

    #[test]
    fn loads_parent_root_memory_and_nested_instructions_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let child = repo.join("apps/web");
        std::fs::create_dir_all(child.join("src")).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join("AGENTS.md"), "Parent rule.").unwrap();
        std::fs::write(child.join("AGENTS.md"), "Root rule.").unwrap();
        std::fs::write(child.join("HILO.md"), "Remember the API shape.").unwrap();
        std::fs::write(child.join("src/AGENTS.md"), "Nested rule.").unwrap();

        let project = child.canonicalize().unwrap();
        let resources = load(&project);
        let instructions = resources.instructions.unwrap();
        let parent = instructions.find("Parent rule.").unwrap();
        let root = instructions.find("Root rule.").unwrap();
        let memory = instructions.find("Remember the API shape.").unwrap();
        let nested = instructions.find("Nested rule.").unwrap();
        assert!(parent < root && root < memory && memory < nested);
        assert!(instructions.contains("project memory"));
        assert!(
            resources
                .sources
                .contains(&repo.canonicalize().unwrap().join("AGENTS.md"))
        );
        assert!(resources.sources.contains(&project.join("AGENTS.md")));
        assert!(resources.sources.contains(&project.join("HILO.md")));
        assert!(resources.sources.contains(&project.join("src/AGENTS.md")));
    }

    #[test]
    fn loads_pinned_files_and_rejects_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("repo");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::create_dir_all(project.join(".hilo")).unwrap();
        std::fs::write(project.join("src/lib.rs"), "pub fn pinned() {}\n").unwrap();
        std::fs::write(project.join(".hilo/pinned"), "src/lib.rs\n../outside.txt\n").unwrap();
        let project = project.canonicalize().unwrap();
        let resources = load(&project);
        let instructions = resources.instructions.unwrap();
        assert!(instructions.contains("Pinned project files"));
        assert!(instructions.contains("pub fn pinned()"));
        assert!(resources.sources.contains(&project.join("src/lib.rs")));
        assert!(!instructions.contains("outside"));
    }

    #[test]
    fn generates_a_starter_agents_file_from_project_manifests() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        let text = generate_initial_agents(dir.path());
        assert!(text.starts_with("# AGENTS.md"));
        assert!(text.contains("Rust"));
        assert!(text.contains("`Cargo.toml`"));
        assert!(text.contains("cargo test --workspace"));
        assert!(text.contains("src/"));
    }
}
