//! Open files in the user's preferred external editor.
//!
//! Resolution order: `$HILO_EDITOR`, then `$VISUAL`, then `$EDITOR`, then the
//! platform default opener (`open` on macOS, `xdg-open` on Linux, `cmd /C
//! start` on Windows). Commands are spawned detached; the GUI never embeds an
//! editor.

use std::path::Path;
use std::process::Command;

/// The command and arguments used to open a file, separated for testability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCommand {
    pub program: String,
    pub args: Vec<String>,
    /// True when the final path argument should carry a `:line` suffix (for
    /// `code -g`, Zed, Sublime, and similar editors).
    pub line_suffix: bool,
}

impl OpenCommand {
    pub fn spawn(&self, path: &Path, line: Option<u32>) -> std::io::Result<()> {
        let mut command = Command::new(&self.program);
        command.args(&self.args);
        if self.line_suffix {
            if let Some(line) = line {
                command.arg(format!("{}:{line}", path.display()));
            } else {
                command.arg(path);
            }
        } else {
            command.arg(path);
        }
        command.spawn().map(|_| ())
    }
}

/// Resolve the open command for a file, preferring an editor env var and
/// falling back to the platform default opener.
pub fn open_command(path: &Path, env: impl Fn(&str) -> Option<String>) -> OpenCommand {
    open_command_at(path, None, env)
}

/// Resolve the open command, including an optional 1-based line number for
/// editors that support jump-to-line.
pub fn open_command_at(
    path: &Path,
    line: Option<u32>,
    env: impl Fn(&str) -> Option<String>,
) -> OpenCommand {
    for key in ["HILO_EDITOR", "VISUAL", "EDITOR"] {
        if let Some(value) = env(key).filter(|value| !value.trim().is_empty()) {
            let mut parts = split_command(&value);
            if let Some(program) = parts.first().cloned() {
                parts.remove(0);
                let name = program_name(&program);
                if is_vim_like(name) {
                    let line = line.unwrap_or(1);
                    parts.insert(0, format!("+{line}"));
                    return OpenCommand {
                        program,
                        args: parts,
                        line_suffix: false,
                    };
                }
                if is_goto_editor(name) {
                    if is_vscode_family(name) && !parts.iter().any(|argument| argument == "-g") {
                        parts.push("-g".to_string());
                    }
                    return OpenCommand {
                        program,
                        args: parts,
                        line_suffix: true,
                    };
                }
                return OpenCommand {
                    program,
                    args: parts,
                    line_suffix: false,
                };
            }
        }
    }
    platform_default(path)
}

/// Open `path` in an external editor using the current environment.
pub fn open_in_editor(path: &Path) -> std::io::Result<()> {
    open_in_editor_at(path, None)
}

/// Open `path` at an optional 1-based line in an external editor.
pub fn open_in_editor_at(path: &Path, line: Option<u32>) -> std::io::Result<()> {
    let command = open_command_at(path, line, |key| std::env::var(key).ok());
    command.spawn(path, line)
}

fn platform_default(path: &Path) -> OpenCommand {
    match std::env::consts::OS {
        "macos" => OpenCommand {
            program: "open".into(),
            args: Vec::new(),
            line_suffix: false,
        },
        "windows" => OpenCommand {
            program: "cmd".into(),
            // `start` treats the first quoted argument as the window title.
            args: vec!["/C".into(), "start".into(), String::new()],
            line_suffix: false,
        },
        _ => {
            let _ = path;
            OpenCommand {
                program: "xdg-open".into(),
                args: Vec::new(),
                line_suffix: false,
            }
        }
    }
}

fn program_name(program: &str) -> &str {
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program)
}

fn is_vim_like(name: &str) -> bool {
    matches!(name, "vim" | "nvim" | "vi" | "nano" | "emacs")
}

fn is_vscode_family(name: &str) -> bool {
    matches!(
        name,
        "code" | "code-insiders" | "codium" | "cursor" | "windsurf"
    )
}

fn is_goto_editor(name: &str) -> bool {
    is_vscode_family(name) || matches!(name, "zed" | "zeditor" | "subl" | "sublime_text")
}

fn split_command(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in raw.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_with(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let owned: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        move |key| {
            owned
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        }
    }

    #[test]
    fn editor_env_takes_priority_with_quoted_args() {
        let command = open_command(
            Path::new("src/main.rs"),
            env_with(&[("HILO_EDITOR", "code --wait"), ("EDITOR", "nano")]),
        );
        assert_eq!(command.program, "code");
        assert_eq!(command.args, vec!["--wait", "-g"]);
        assert!(command.line_suffix);
    }

    #[test]
    fn vim_like_editor_gets_line_argument() {
        let command = open_command_at(
            Path::new("src/main.rs"),
            Some(42),
            env_with(&[("EDITOR", "nvim")]),
        );
        assert_eq!(command.program, "nvim");
        assert_eq!(command.args, vec!["+42"]);
        assert!(!command.line_suffix);
    }

    #[test]
    fn code_jumps_to_line_with_goto_flag() {
        let command = open_command_at(
            Path::new("src/main.rs"),
            Some(7),
            env_with(&[("VISUAL", "code --wait")]),
        );
        assert_eq!(command.program, "code");
        assert_eq!(command.args, vec!["--wait", "-g"]);
        assert!(command.line_suffix);
    }

    #[test]
    fn blank_env_falls_back_to_platform_default() {
        let command = open_command(Path::new("src/main.rs"), env_with(&[("EDITOR", "   ")]));
        let expected = match std::env::consts::OS {
            "macos" => "open",
            "windows" => "cmd",
            _ => "xdg-open",
        };
        assert_eq!(command.program, expected);
        assert!(!command.line_suffix);
    }
}
