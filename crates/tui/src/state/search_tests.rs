use super::*;
use hilo_core::session::{Session, SessionMeta};
use std::path::PathBuf;

fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn state() -> TuiState {
    let mut s = TuiState::from_session(&Session::new(SessionMeta::new(
        PathBuf::from("/repo"),
        "local",
        "qwen",
    )));
    s.entries
        .push(TranscriptEntry::new(Speaker::User, "first question"));
    s.entries.push(TranscriptEntry::new(
        Speaker::Assistant,
        "answer with needle",
    ));
    s.entries
        .push(TranscriptEntry::new(Speaker::Tool, "bash\nneedle output"));
    s.entries
        .push(TranscriptEntry::new(Speaker::Assistant, "another needle"));
    s
}

#[test]
fn find_command_sets_query_matches_and_scroll_target() {
    let mut s = state();
    s.input = "/find NEEDLE".into();
    assert!(matches!(press(&mut s, KeyCode::Enter), Action::None));
    assert_eq!(s.search_query, "NEEDLE");
    assert_eq!(s.search_matches, vec![1, 2, 3]);
    assert_eq!(s.search_match_index, 0);
    assert_eq!(s.scroll_to_entry, Some(1));
    assert!(s.status.contains("match 1/3"));
}

#[test]
fn find_without_argument_opens_the_search_prompt() {
    let mut s = state();
    s.input = "/find".into();
    press(&mut s, KeyCode::Enter);
    assert!(s.search_open);
    assert!(s.search_query.is_empty());
}

#[test]
fn ctrl_f_types_live_matches_and_enter_keeps_them() {
    let mut s = state();
    let ctrl_f = s.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
    assert!(matches!(ctrl_f, Action::None));
    assert!(s.search_open);
    for ch in "needle".chars() {
        press(&mut s, KeyCode::Char(ch));
    }
    assert_eq!(s.search_matches, vec![1, 2, 3]);
    assert_eq!(s.scroll_to_entry, Some(1));
    press(&mut s, KeyCode::Enter);
    assert!(!s.search_open);
    assert_eq!(s.search_query, "needle");
    assert_eq!(s.search_matches, vec![1, 2, 3]);
    assert!(s.status.contains("match 1/3"));
}

#[test]
fn n_and_shift_n_cycle_matches_with_wrap() {
    let mut s = state();
    s.input = "/find needle".into();
    press(&mut s, KeyCode::Enter);
    s.cursor = 0;

    press(&mut s, KeyCode::Char('n'));
    assert_eq!(s.search_match_index, 1);
    assert_eq!(s.scroll_to_entry, Some(2));
    press(&mut s, KeyCode::Char('n'));
    assert_eq!(s.search_match_index, 2);
    assert_eq!(s.scroll_to_entry, Some(3));
    press(&mut s, KeyCode::Char('n'));
    assert_eq!(s.search_match_index, 0);
    assert_eq!(s.scroll_to_entry, Some(1));

    press(&mut s, KeyCode::Char('N'));
    assert_eq!(s.search_match_index, 2);
    assert_eq!(s.scroll_to_entry, Some(3));
}

#[test]
fn esc_clears_search_and_esc_in_prompt_cancels_it() {
    let mut s = state();
    s.input = "/find needle".into();
    press(&mut s, KeyCode::Enter);
    press(&mut s, KeyCode::Esc);
    assert!(!s.search_active());
    assert!(s.search_matches.is_empty());
    assert_eq!(s.status, "search cleared");

    s.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
    press(&mut s, KeyCode::Char('x'));
    press(&mut s, KeyCode::Esc);
    assert!(!s.search_open);
    assert!(!s.search_active());
}

#[test]
fn search_handles_missing_matches_and_empty_query() {
    let mut s = state();
    s.input = "/find missing".into();
    press(&mut s, KeyCode::Enter);
    assert!(s.search_matches.is_empty());
    assert!(s.status.contains("no matches"));
    press(&mut s, KeyCode::Char('n'));
    assert!(s.status.contains("no matches"));

    s.input.clear();
    s.input = "/find".into();
    press(&mut s, KeyCode::Enter);
    assert!(s.search_open);
    press(&mut s, KeyCode::Enter);
    assert!(!s.search_open);
    assert!(!s.search_active());
    assert_eq!(s.status, "search cleared");
}

#[test]
fn find_ignores_case_and_search_prompt_backspace_removes_chars() {
    let mut s = state();
    s.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
    for ch in "NEEDLE".chars() {
        press(&mut s, KeyCode::Char(ch));
    }
    assert_eq!(s.search_matches.len(), 3);
    press(&mut s, KeyCode::Backspace);
    assert_eq!(s.search_query, "NEEDL");
    assert_eq!(s.search_matches.len(), 3);
}
