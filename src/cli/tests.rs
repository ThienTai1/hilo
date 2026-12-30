//! CLI question parsing tests.

use super::ui::{parse_multi_selection, parse_single_selection};
use super::*;
use crate::interaction::QuestionOption;

fn question() -> UserQuestion {
    UserQuestion {
        header: "Database".into(),
        question: "Which database?".into(),
        options: vec![
            QuestionOption {
                label: "SQLite".into(),
                description: None,
            },
            QuestionOption {
                label: "PostgreSQL".into(),
                description: None,
            },
        ],
        multi_select: false,
        allow_custom: true,
    }
}

#[test]
fn cli_parses_single_by_number_or_label() {
    let question = question();
    assert_eq!(
        parse_single_selection("1", &question).as_deref(),
        Some("SQLite")
    );
    assert_eq!(
        parse_single_selection("postgresql", &question).as_deref(),
        Some("PostgreSQL")
    );
    assert_eq!(parse_single_selection("MySQL", &question), None);
}

#[test]
fn cli_parses_desktop_permissions_subcommand() {
    use clap::Parser;

    let cli = Cli::try_parse_from(["hilo", "desktop", "permissions"]).unwrap();
    assert!(matches!(
        cli.command,
        Some(Command::Desktop {
            command: DesktopCommand::Permissions {
                request: false,
                open_settings: false,
            }
        })
    ));

    let cli = Cli::try_parse_from([
        "hilo",
        "desktop",
        "permissions",
        "--request",
        "--open-settings",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Some(Command::Desktop {
            command: DesktopCommand::Permissions {
                request: true,
                open_settings: true,
            }
        })
    ));
}

#[test]
fn cli_parses_multi_selections_and_rejects_invalid_tokens() {
    assert_eq!(parse_multi_selection("2, 1 2", 3), Some(vec![1, 0]));
    assert_eq!(parse_multi_selection("1, 4", 3), None);
    assert_eq!(parse_multi_selection("", 3), None);
    assert_eq!(parse_multi_selection("custom answer", 3), None);
}

#[test]
fn cli_gui_is_default_and_tui_conflicts_with_gui() {
    use clap::Parser;

    let cli = Cli::try_parse_from(["hilo"]).unwrap();
    assert!(!cli.gui && !cli.tui);
    let cli = Cli::try_parse_from(["hilo", "--gui"]).unwrap();
    assert!(cli.gui);
    let cli = Cli::try_parse_from(["hilo", "--tui"]).unwrap();
    assert!(cli.tui);
    assert!(Cli::try_parse_from(["hilo", "--gui", "--tui"]).is_err());
}
