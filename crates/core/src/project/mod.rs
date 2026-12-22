use std::{
    fs,
    path::{Path, PathBuf},
};

pub mod git;

/// Project files for composer @mentions. Git repositories use `ls-files` so
/// ignored/build output stays hidden; other directories use a bounded,
/// best-effort fallback that skips `.git`, `target`, and `node_modules`.
pub fn list_files(root: &Path) -> Vec<String> {
    if let Some(files) = git::list_files(root) {
        return files.into_iter().take(10_000).collect();
    }
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if files.len() >= 10_000 {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(|entry| entry.ok()) {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                if matches!(
                    name.as_ref(),
                    ".git" | ".hg" | ".svn" | "target" | "node_modules"
                ) || (dir == root && name.starts_with('.'))
                {
                    continue;
                }
                stack.push(path);
            } else if file_type.is_file()
                && let Ok(relative) = path.strip_prefix(root)
            {
                files.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    files.sort();
    files.dedup();
    files.truncate(10_000);
    files
}

/// Read-only project snapshot used by presentation clients. It never mutates
/// the repository and never runs a shell command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInfo {
    pub name: String,
    pub root: PathBuf,
    pub git_root: Option<PathBuf>,
    pub git_branch: Option<String>,
    /// Name of the linked worktree when `.git` is a file, otherwise `None`.
    pub git_worktree: Option<String>,
}

impl ProjectInfo {
    pub fn detect(root: &Path) -> Self {
        let name = root
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("N/A")
            .to_string();

        let git = detect_git(root);
        Self {
            name,
            root: root.to_path_buf(),
            git_root: git.as_ref().map(|info| info.root.clone()),
            git_branch: git.as_ref().and_then(|info| info.branch.clone()),
            git_worktree: git.and_then(|info| info.worktree),
        }
    }
}

struct GitInfo {
    root: PathBuf,
    branch: Option<String>,
    worktree: Option<String>,
}

fn detect_git(root: &Path) -> Option<GitInfo> {
    let dot_git = root.join(".git");
    let metadata = fs::metadata(&dot_git).ok()?;

    if metadata.is_dir() {
        let branch = read_branch(&dot_git.join("HEAD"));
        return Some(GitInfo {
            root: root.to_path_buf(),
            branch,
            worktree: None,
        });
    }

    // A worktree or submodule has `.git` as a file containing `gitdir: ...`.
    let contents = fs::read_to_string(&dot_git).ok()?;
    let target = contents
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))?
        .trim();
    let git_dir = resolve_relative(root, Path::new(target));

    let branch = read_branch(&git_dir.join("HEAD")).or_else(|| {
        let common = fs::read_to_string(git_dir.join("commondir")).ok()?;
        let common_dir = resolve_relative(&git_dir, Path::new(common.trim()));
        read_branch(&common_dir.join("HEAD"))
    });

    let worktree = git_dir
        .ancestors()
        .find(|ancestor| ancestor.file_name().and_then(|name| name.to_str()) == Some("worktrees"))
        .and_then(|worktrees| git_dir.strip_prefix(worktrees).ok())
        .and_then(|rest| rest.components().next())
        .map(|component| component.as_os_str().to_string_lossy().into_owned());

    Some(GitInfo {
        root: root.to_path_buf(),
        branch,
        worktree,
    })
}

fn resolve_relative(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn read_branch(head: &Path) -> Option<String> {
    let head = fs::read_to_string(head).ok()?;
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref:") {
        let reference = reference.trim();
        let short = reference.strip_prefix("refs/heads/").unwrap_or(reference);
        Some(short.to_string())
    } else if head.is_empty() {
        None
    } else {
        Some(format!(
            "detached@{}",
            head.chars().take(8).collect::<String>()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_name_without_git() {
        let dir = tempfile::tempdir().unwrap();
        let info = ProjectInfo::detect(dir.path());
        assert_eq!(info.name, dir.path().file_name().unwrap().to_str().unwrap());
        assert!(info.git_branch.is_none());
        assert!(info.git_worktree.is_none());
    }

    #[test]
    fn detects_branch_from_dot_git_directory() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        fs::create_dir(&git).unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();

        let info = ProjectInfo::detect(dir.path());
        assert_eq!(info.git_branch.as_deref(), Some("main"));
        assert!(info.git_worktree.is_none());
    }

    #[test]
    fn detects_worktree_from_dot_git_file() {
        let dir = tempfile::tempdir().unwrap();
        let main_git = dir.path().join("main.git");
        fs::create_dir_all(main_git.join("worktrees/feature")).unwrap();
        fs::write(
            main_git.join("worktrees/feature/HEAD"),
            "ref: refs/heads/feature\n",
        )
        .unwrap();
        let worktree = dir.path().join("feature");
        fs::create_dir(&worktree).unwrap();
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", main_git.join("worktrees/feature").display()),
        )
        .unwrap();

        let info = ProjectInfo::detect(&worktree);
        assert_eq!(info.git_branch.as_deref(), Some("feature"));
        assert_eq!(info.git_worktree.as_deref(), Some("feature"));
    }

    #[test]
    fn detects_detached_head() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        fs::create_dir(&git).unwrap();
        fs::write(
            git.join("HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();

        let info = ProjectInfo::detect(dir.path());
        assert_eq!(info.git_branch.as_deref(), Some("detached@01234567"));
    }

    #[test]
    fn lists_project_files_with_safe_fallback_exclusions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/guide.md"), "# Guide").unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("target/debug/binary"), "bin").unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join("node_modules/pkg/index.js"), "js").unwrap();

        let files = list_files(root);
        assert!(files.contains(&"src/main.rs".to_string()));
        assert!(files.contains(&"docs/guide.md".to_string()));
        assert!(!files.iter().any(|path| path.starts_with(".git/")));
        assert!(!files.iter().any(|path| path.starts_with("target/")));
        assert!(!files.iter().any(|path| path.starts_with("node_modules/")));
    }
}
