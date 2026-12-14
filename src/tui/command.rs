use crate::config::EditableSettings;
use crate::permission::ApprovalDecision;

use super::state::Action;

/// A typed command the presentation loop executes. Keeping these explicit
/// makes key handling testable without starting the agent or a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiCommand {
    Submit(String),
    Interrupt,
    Approve {
        request_id: String,
        decision: ApprovalDecision,
    },
    SwitchModel(String),
    SaveSettings(EditableSettings),
    LoadOllamaModels(String),
    SelectOllamaModel(String),
    Refresh,
    Quit,
}

/// Slash commands understood by the TUI. They are handled by the TUI state or
/// translated into [`TuiCommand`]s; they never reach the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashCommand {
    Help,
    Model(Option<String>),
    Settings,
    Clear,
    Quit,
    Reasoning,
    Unknown(String),
}

impl SlashCommand {
    pub fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        let rest = input.strip_prefix('/')?;
        let mut parts = rest.split_whitespace();
        let name = parts.next().unwrap_or_default();
        let argument = parts.next();

        Some(match name {
            "help" | "h" | "?" if argument.is_none() => Self::Help,
            "model" | "m" => Self::Model(argument.map(str::to_string)),
            "settings" | "config" if argument.is_none() => Self::Settings,
            "clear" if argument.is_none() => Self::Clear,
            "quit" if argument.is_none() => Self::Quit,
            "reasoning" | "think" if argument.is_none() => Self::Reasoning,
            _ => Self::Unknown(input.to_string()),
        })
    }
}

impl Action {
    pub fn into_command(self) -> Option<TuiCommand> {
        match self {
            Action::None => None,
            Action::Quit => Some(TuiCommand::Quit),
            Action::Refresh => Some(TuiCommand::Refresh),
            Action::Submit(prompt) => Some(TuiCommand::Submit(prompt)),
            Action::Interrupt => Some(TuiCommand::Interrupt),
            Action::SwitchModel(name) => Some(TuiCommand::SwitchModel(name)),
            Action::SaveSettings(settings) => Some(TuiCommand::SaveSettings(settings)),
            Action::LoadOllamaModels(endpoint) => Some(TuiCommand::LoadOllamaModels(endpoint)),
            Action::SelectOllamaModel(model) => Some(TuiCommand::SelectOllamaModel(model)),
            Action::Approval {
                request_id,
                decision,
            } => Some(TuiCommand::Approve {
                request_id,
                decision,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_actions_to_typed_commands() {
        assert_eq!(
            Action::Submit("hi".into()).into_command(),
            Some(TuiCommand::Submit("hi".into()))
        );
        assert_eq!(
            Action::Approval {
                request_id: "a1".into(),
                decision: ApprovalDecision::AlwaysAllow,
            }
            .into_command(),
            Some(TuiCommand::Approve {
                request_id: "a1".into(),
                decision: ApprovalDecision::AlwaysAllow,
            })
        );
        assert_eq!(Action::None.into_command(), None);
    }

    #[test]
    fn parses_slash_commands() {
        assert_eq!(SlashCommand::parse("hello"), None);
        assert_eq!(SlashCommand::parse("/help"), Some(SlashCommand::Help));
        assert_eq!(
            SlashCommand::parse("/model"),
            Some(SlashCommand::Model(None))
        );
        assert_eq!(
            SlashCommand::parse("/model cloud"),
            Some(SlashCommand::Model(Some("cloud".into())))
        );
        assert_eq!(
            SlashCommand::parse("/settings"),
            Some(SlashCommand::Settings)
        );
        assert_eq!(SlashCommand::parse("/clear"), Some(SlashCommand::Clear));
        assert_eq!(SlashCommand::parse("/quit"), Some(SlashCommand::Quit));
        assert_eq!(
            SlashCommand::parse("/reasoning"),
            Some(SlashCommand::Reasoning)
        );
        assert!(matches!(
            SlashCommand::parse("/nope"),
            Some(SlashCommand::Unknown(_))
        ));
    }
}
