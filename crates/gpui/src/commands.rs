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
    Reasoning,
    Sidebar,
    Quit,
    Sessions(Option<String>),
    Resume(String),
    Rename(Option<String>),
    Export(Option<String>),
    Fork(Option<String>),
    Compact(Option<String>),
    Models(Option<String>),
    Status,
    Git,
    Permissions,
    Desktop,
    Undo,
    Reload,
    Init,
    Find(Option<String>),
    Unknown(String),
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
        usage: "/sessions [query]",
        description: "browse or search saved sessions",
    },
    CommandSpec {
        usage: "/resume <id>",
        description: "restore a session by id or prefix",
    },
    CommandSpec {
        usage: "/rename [title]",
        description: "rename the active session",
    },
    CommandSpec {
        usage: "/fork [title]",
        description: "fork the active session at its tip",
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
        usage: "/reasoning",
        description: "toggle model reasoning visibility",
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
        usage: "/git",
        description: "inspect working-tree status and diff",
    },
    CommandSpec {
        usage: "/permissions",
        description: "manage session and persistent grants",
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
        usage: "/quit",
        description: "close Hilo",
    },
];

/// Parse one composer submission as a slash command. Returns `None` for
/// ordinary prompts.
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
        "reasoning" | "think" if argument.is_none() => GuiCommand::Reasoning,
        "sidebar" if argument.is_none() => GuiCommand::Sidebar,
        "quit" | "q" if argument.is_none() => GuiCommand::Quit,
        "sessions" | "session" => GuiCommand::Sessions(argument),
        "resume" => match argument {
            Some(id) => GuiCommand::Resume(id),
            None => GuiCommand::Sessions(None),
        },
        "rename" => GuiCommand::Rename(argument),
        "export" => GuiCommand::Export(argument),
        "fork" => GuiCommand::Fork(argument),
        "compact" => GuiCommand::Compact(argument),
        "model" | "m" | "models" => GuiCommand::Models(argument),
        "status" | "metrics" if argument.is_none() => GuiCommand::Status,
        "git" if argument.is_none() => GuiCommand::Git,
        "permissions" | "perms" if argument.is_none() => GuiCommand::Permissions,
        "desktop" if argument.is_none() => GuiCommand::Desktop,
        "undo" if argument.is_none() => GuiCommand::Undo,
        "reload" if argument.is_none() => GuiCommand::Reload,
        "init" if argument.is_none() => GuiCommand::Init,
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
        assert_eq!(
            parse("/sessions auth bug"),
            Some(GuiCommand::Sessions(Some("auth bug".into())))
        );
        assert_eq!(parse("/resume abc"), Some(GuiCommand::Resume("abc".into())));
        assert_eq!(parse("/resume"), Some(GuiCommand::Sessions(None)));
        assert_eq!(
            parse("/rename my task"),
            Some(GuiCommand::Rename(Some("my task".into())))
        );
        assert_eq!(
            parse("/fork experiment"),
            Some(GuiCommand::Fork(Some("experiment".into())))
        );
        assert_eq!(
            parse("/compact keep notes"),
            Some(GuiCommand::Compact(Some("keep notes".into())))
        );
        assert_eq!(
            parse("/find auth"),
            Some(GuiCommand::Find(Some("auth".into())))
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
        assert!(names.contains(&"/sessions"));
        assert!(names.contains(&"/sidebar"));
        assert!(names.contains(&"/status"));
        assert!(
            completions("/se")
                .iter()
                .any(|s| s.usage == "/sessions [query]")
        );
        assert!(completions("hello").is_empty());
        assert!(completions("/model cloud").is_empty());
    }
}
