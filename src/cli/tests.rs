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
fn cli_parses_multi_selections_and_rejects_invalid_tokens() {
    assert_eq!(parse_multi_selection("2, 1 2", 3), Some(vec![1, 0]));
    assert_eq!(parse_multi_selection("1, 4", 3), None);
    assert_eq!(parse_multi_selection("", 3), None);
    assert_eq!(parse_multi_selection("custom answer", 3), None);
}
