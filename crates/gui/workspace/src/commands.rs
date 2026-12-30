//! Slash command parsing and the command palette catalog for the desktop UI.
//!
//! Commands are presentation-side: they never reach the model and are parsed
//! without depending on the TUI crate so the GPUI client stays standalone.

/// A desktop command parsed from composer input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuiCommand {
    Help,
    New,
    Clear,
    Sidebar,
    Quit,
    Sessions(Option<String>),
    Resume(String),
    Rename(Option<String>),
    Export(Option<String>),
    Fork(Option<String>),
    ForkAt { entry: usize, title: Option<String> },
    Import(String),
    Compact(Option<String>),
    Models(Option<String>),
    Status,
    Git,
    Permissions,
    Desktop,
    Undo,
    Reload,
    Init,
    Pin(String),
    Unpin(String),
    ChangeDirectory(Option<String>),
    Copy(Option<String>),
    Update,
    Tasks,
    Resources(ResourceTab),
    Settings,
    Find(Option<String>),
    Unknown(String),
}

/// Which catalog the Resources panel shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResourceTab {
    #[default]
    Mcp,
    Skills,
}

/// One entry shown in help and command autocomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    pub usage: &'static str,
    pub description: &'static str,
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        usage: "/help",
        description: "show keyboard shortcuts and commands",
    },
    CommandSpec {
        usage: "/new",
        description: "start a new session",
    },
    CommandSpec {
        usage: "/resume [id|query]",
        description: "restore by id/prefix, search by text, or open the picker",
    },
    CommandSpec {
        usage: "/rename [title]",
        description: "rename the active session (no title opens an editor)",
    },
    CommandSpec {
        usage: "/fork [--at <n>] [title]",
        description: "fork at the tip or at a chosen message",
    },
    CommandSpec {
        usage: "/import <path>",
        description: "import an exported session archive",
    },
    CommandSpec {
        usage: "/export [path]",
        description: "export the active session as JSON",
    },
    CommandSpec {
        usage: "/model [endpoint]",
        description: "switch endpoint or pick a model",
    },
    CommandSpec {
        usage: "/compact [notes]",
        description: "compact the active session context",
    },
    CommandSpec {
        usage: "/clear",
        description: "clear the visible transcript",
    },
    CommandSpec {
        usage: "/sidebar",
        description: "toggle the session sidebar",
    },
    CommandSpec {
        usage: "/find [text]",
        description: "search the visible transcript",
    },
    CommandSpec {
        usage: "/copy [latest|code]",
        description: "copy the latest reply or latest code block",
    },
    CommandSpec {
        usage: "/git",
        description: "inspect working-tree status and diff",
    },
    CommandSpec {
        usage: "/permissions",
        description: "manage session and persistent grants",
    },
    CommandSpec {
        usage: "/settings",
        description: "edit endpoint, runtime, display, and permission settings",
    },
    CommandSpec {
        usage: "/tasks",
        description: "inspect and cancel background subagent tasks",
    },
    CommandSpec {
        usage: "/mcp",
        description: "inspect MCP tools and enable or disable them",
    },
    CommandSpec {
        usage: "/skills",
        description: "browse discovered project skills",
    },
    CommandSpec {
        usage: "/skills <name> [request]",
        description: "invoke a project skill as part of a prompt",
    },
    CommandSpec {
        usage: "/desktop",
        description: "inspect desktop permissions, windows, and accessibility",
    },
    CommandSpec {
        usage: "/status",
        description: "show session, model, and usage details",
    },
    CommandSpec {
        usage: "/undo",
        description: "revert files written by the last turn",
    },
    CommandSpec {
        usage: "/reload",
        description: "reload project instructions and skills",
    },
    CommandSpec {
        usage: "/init",
        description: "create a starter AGENTS.md",
    },
    CommandSpec {
        usage: "/pin <path>",
        description: "include a repository file in project context",
    },
    CommandSpec {
        usage: "/unpin <path>",
        description: "remove a pinned repository file from context",
    },
    CommandSpec {
        usage: "/cd [path]",
        description: "switch the active project directory",
    },
    CommandSpec {
        usage: "/update",
        description: "update Hilo from source",
    },
    CommandSpec {
        usage: "/quit",
        description: "close Hilo",
    },
];

/// Parse one composer submission as a slash command. Returns `None` for
/// ordinary prompts, including `/skills <name>` which the agent expands.
pub fn parse(input: &str) -> Option<GuiCommand> {
    let input = input.trim();
    let rest = input.strip_prefix('/')?;
    let name = rest.split_whitespace().next().unwrap_or_default();
    let argument = rest
        .trim()
        .strip_prefix(name)
        .map(str::trim)
        .filter(|argument| !argument.is_empty())
        .map(str::to_string);
    Some(match name {
        "help" | "h" | "?" if argument.is_none() => GuiCommand::Help,
        "new" if argument.is_none() => GuiCommand::New,
        "clear" if argument.is_none() => GuiCommand::Clear,
        "sidebar" if argument.is_none() => GuiCommand::Sidebar,
        "quit" | "q" if argument.is_none() => GuiCommand::Quit,
        "resume" => match argument {
            Some(id) => GuiCommand::Resume(id),
            None => GuiCommand::Sessions(None),
        },
        "rename" => GuiCommand::Rename(argument),
        "export" => GuiCommand::Export(argument),
        "import" => match argument {
            Some(path) => GuiCommand::Import(path),
            None => GuiCommand::Unknown(input.to_string()),
        },
        "fork" => match argument {
            None => GuiCommand::Fork(None),
            Some(raw) if raw == "--at" => GuiCommand::Unknown(input.to_string()),
            Some(raw) => {
                if let Some(rest) = raw.strip_prefix("--at ") {
                    let rest = rest.trim();
                    let (number, title) = match rest.split_once(char::is_whitespace) {
                        Some((number, title)) => (
                            number,
                            Some(title.trim().to_string()).filter(|title| !title.is_empty()),
                        ),
                        None => (rest, None),
                    };
                    match number.parse::<usize>() {
                        Ok(number) if number > 0 => GuiCommand::ForkAt {
                            entry: number - 1,
                            title,
                        },
                        _ => GuiCommand::Unknown(input.to_string()),
                    }
                } else {
                    GuiCommand::Fork(Some(raw))
                }
            }
        },
        "compact" => GuiCommand::Compact(argument),
        "model" | "m" | "models" => GuiCommand::Models(argument),
        "status" | "metrics" if argument.is_none() => GuiCommand::Status,
        "git" if argument.is_none() => GuiCommand::Git,
        "permissions" | "perms" if argument.is_none() => GuiCommand::Permissions,
        "desktop" if argument.is_none() => GuiCommand::Desktop,
        "settings" | "config" if argument.is_none() => GuiCommand::Settings,
        "undo" if argument.is_none() => GuiCommand::Undo,
        "reload" if argument.is_none() => GuiCommand::Reload,
        "init" if argument.is_none() => GuiCommand::Init,
        "pin" => match argument {
            Some(path) => GuiCommand::Pin(path),
            None => GuiCommand::Unknown(input.to_string()),
        },
        "unpin" => match argument {
            Some(path) => GuiCommand::Unpin(path),
            None => GuiCommand::Unknown(input.to_string()),
        },
        "cd" => GuiCommand::ChangeDirectory(argument),
        "copy" => GuiCommand::Copy(argument),
        "update" if argument.is_none() => GuiCommand::Update,
        "tasks" if argument.is_none() => GuiCommand::Tasks,
        "mcp" if argument.is_none() => GuiCommand::Resources(ResourceTab::Mcp),
        "mcp" => return Some(GuiCommand::Unknown(input.to_string())),
        "skills" => match argument {
            None => GuiCommand::Resources(ResourceTab::Skills),
            Some(_) => return None,
        },
        "find" | "search" => GuiCommand::Find(argument),
        _ => GuiCommand::Unknown(input.to_string()),
    })
}

/// Commands whose usage starts with the partial slash prefix (including the
/// leading `/`), in catalog order.
pub fn completions(prefix: &str) -> Vec<CommandSpec> {
    let prefix = prefix.trim().to_ascii_lowercase();
    if !prefix.starts_with('/') || prefix.contains(char::is_whitespace) {
        return Vec::new();
    }
    COMMANDS
        .iter()
        .copied()
        .filter(|spec| {
            let name = spec.usage.split_whitespace().next().unwrap_or("");
            name.starts_with(&prefix)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_and_aliased_commands() {
        assert_eq!(parse("hello"), None);
        assert_eq!(parse("/help"), Some(GuiCommand::Help));
        assert_eq!(parse("/?"), Some(GuiCommand::Help));
        assert_eq!(parse("/new"), Some(GuiCommand::New));
        assert_eq!(parse("/model"), Some(GuiCommand::Models(None)));
        assert_eq!(
            parse("/model cloud"),
            Some(GuiCommand::Models(Some("cloud".into())))
        );
        assert_eq!(parse("/resume abc"), Some(GuiCommand::Resume("abc".into())));
        assert_eq!(parse("/resume"), Some(GuiCommand::Sessions(None)));
        assert_eq!(
            parse("/rename my task"),
            Some(GuiCommand::Rename(Some("my task".into())))
        );
        assert_eq!(parse("/rename"), Some(GuiCommand::Rename(None)));
        assert_eq!(
            parse("/fork experiment"),
            Some(GuiCommand::Fork(Some("experiment".into())))
        );
        assert_eq!(
            parse("/fork --at 3 new branch"),
            Some(GuiCommand::ForkAt {
                entry: 2,
                title: Some("new branch".into())
            })
        );
        assert!(matches!(
            parse("/fork --at zero"),
            Some(GuiCommand::Unknown(_))
        ));
        assert_eq!(
            parse("/compact keep notes"),
            Some(GuiCommand::Compact(Some("keep notes".into())))
        );
        assert_eq!(
            parse("/find auth"),
            Some(GuiCommand::Find(Some("auth".into())))
        );
        assert_eq!(
            parse("/cd ../other"),
            Some(GuiCommand::ChangeDirectory(Some("../other".into())))
        );
        assert_eq!(parse("/cd"), Some(GuiCommand::ChangeDirectory(None)));
        assert_eq!(
            parse("/import backup.json"),
            Some(GuiCommand::Import("backup.json".into()))
        );
        assert_eq!(parse("/tasks"), Some(GuiCommand::Tasks));
        assert_eq!(parse("/mcp"), Some(GuiCommand::Resources(ResourceTab::Mcp)));
        assert_eq!(
            parse("/skills"),
            Some(GuiCommand::Resources(ResourceTab::Skills))
        );
        assert_eq!(parse("/skills review this diff"), None);
        assert_eq!(parse("/settings"), Some(GuiCommand::Settings));
        assert_eq!(parse("/copy"), Some(GuiCommand::Copy(None)));
        assert_eq!(
            parse("/copy code"),
            Some(GuiCommand::Copy(Some("code".into())))
        );
        assert_eq!(parse("/update"), Some(GuiCommand::Update));
        assert_eq!(
            parse("/mcp on server__tool"),
            Some(GuiCommand::Unknown("/mcp on server__tool".into()))
        );
    }

    #[test]
    fn rejects_unexpected_arguments() {
        assert!(matches!(parse("/new extra"), Some(GuiCommand::Unknown(_))));
        assert!(matches!(parse("/task"), Some(GuiCommand::Unknown(_))));
    }

    #[test]
    fn completions_filter_by_command_name() {
        let matches = completions("/s");
        let names: Vec<&str> = matches
            .iter()
            .map(|spec| spec.usage.split_whitespace().next().unwrap())
            .collect();
        assert!(names.contains(&"/sidebar"));
        assert!(names.contains(&"/status"));
        assert!(names.contains(&"/settings"));
        assert!(names.contains(&"/skills"));
        assert!(completions("hello").is_empty());
        assert!(completions("/model cloud").is_empty());
    }
}
