use super::*;
use hilo_core::session::{Session, SessionMeta};
use std::path::PathBuf;

fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn state() -> TuiState {
    let mut state = TuiState::from_session(&Session::new(SessionMeta::new(
        PathBuf::from("/repo"),
        "local",
        "qwen",
    )));
    state.project_files = vec![
        "README.md".into(),
        "docs/guide.md".into(),
        "docs/with space.md".into(),
        "src/lib.rs".into(),
        "src/main.rs".into(),
        "tests/mentions.rs".into(),
    ];
    state
}

#[test]
fn at_mentions_filter_project_files_and_rank_prefix_matches() {
    let mut s = state();
    s.input = "please inspect @src/m".into();
    s.cursor = s.input.chars().count();
    let suggestions = s.suggestions();
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].label, "src/main.rs");
    assert_eq!(suggestions[0].detail, "file");
    assert_eq!(suggestions[0].kind, SuggestionKind::File);
    assert_eq!(suggestions[0].completion, "please inspect @src/main.rs ");
    assert_eq!(s.palette_title(), " Files ");

    s.input = "see @guide".into();
    s.cursor = s.input.chars().count();
    let labels: Vec<String> = s.suggestions().into_iter().map(|s| s.label).collect();
    assert_eq!(labels, vec!["docs/guide.md".to_string()]);
}

#[test]
fn bare_at_lists_files_and_ignores_email_like_tokens() {
    let mut s = state();
    s.input = "@".into();
    s.cursor = 1;
    assert_eq!(s.suggestions().len(), 6);

    s.input = "mail me at user@example.com".into();
    s.cursor = s.input.chars().count();
    assert!(s.suggestions().is_empty());
}

#[test]
fn tab_completes_a_mention_and_preserves_the_rest_of_the_prompt() {
    let mut s = state();
    s.input = "compare @src/ma later".into();
    s.cursor = "compare @src/ma".chars().count();
    assert_eq!(s.suggestions().len(), 1);

    assert!(matches!(press(&mut s, KeyCode::Tab), Action::None));
    assert_eq!(s.input, "compare @src/main.rs later");
    assert_eq!(s.cursor, "compare @src/main.rs ".chars().count());
    assert!(s.suggestions().is_empty());
}

#[test]
fn enter_accepts_a_mention_without_sending() {
    let mut s = state();
    s.input = "check @docs/gu".into();
    s.cursor = s.input.chars().count();
    assert!(matches!(press(&mut s, KeyCode::Enter), Action::None));
    assert_eq!(s.input, "check @docs/guide.md ");
    assert!(s.entries.is_empty(), "accepting a mention does not submit");

    let action = press(&mut s, KeyCode::Enter);
    assert!(matches!(action, Action::Submit(prompt) if prompt == "check @docs/guide.md"));
}

#[test]
fn paths_with_spaces_are_quoted_on_completion() {
    let mut s = state();
    s.input = "open @with".into();
    s.cursor = s.input.chars().count();
    let suggestions = s.suggestions();
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].completion, "open @\"docs/with space.md\" ");
    press(&mut s, KeyCode::Tab);
    assert_eq!(s.input, "open @\"docs/with space.md\" ");
}

#[test]
fn escape_dismisses_mentions_until_typing_resumes() {
    let mut s = state();
    s.input = "@sr".into();
    s.cursor = 3;
    assert!(s.palette_visible());
    assert!(matches!(press(&mut s, KeyCode::Esc), Action::None));
    assert!(s.palette_dismissed);
    assert!(!s.palette_visible());
    assert_eq!(s.input, "@sr");

    press(&mut s, KeyCode::Char('c'));
    assert!(!s.palette_dismissed);
    assert_eq!(s.input, "@src");
}

#[test]
fn up_down_select_mentions_and_escape_after_dismissal_clears() {
    let mut s = state();
    s.input = "@s".into();
    s.cursor = 2;
    let labels: Vec<String> = s.suggestions().into_iter().map(|s| s.label).collect();
    assert!(labels.len() >= 2);
    press(&mut s, KeyCode::Down);
    assert_eq!(s.palette_selected, 1);
    let selected = s.suggestions()[1].label.clone();
    assert!(matches!(press(&mut s, KeyCode::Tab), Action::None));
    assert_eq!(s.input, format!("@{selected} "));

    s.input = "@sr".into();
    s.cursor = 3;
    s.palette_dismissed = true;
    press(&mut s, KeyCode::Esc);
    assert!(s.input.is_empty());
}

#[test]
fn slash_completion_still_works_with_tab_and_enter() {
    let mut s = state();
    s.input = "/sk".into();
    s.cursor = 3;
    assert_eq!(s.palette_title(), " Commands ");
    assert!(matches!(press(&mut s, KeyCode::Tab), Action::None));
    assert_eq!(s.input, "/skills ");

    s.input = "/hel".into();
    s.cursor = 4;
    assert!(matches!(press(&mut s, KeyCode::Enter), Action::None));
    assert!(s.help_open);
    assert!(s.input.is_empty(), "submitted slash command clears input");
}
