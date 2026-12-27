use super::*;
use hilo_core::session::{Session, SessionEntry, SessionMeta};
use std::path::PathBuf;

fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn alt(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::ALT))
}

fn state() -> TuiState {
    TuiState::from_session(&Session::new(SessionMeta::new(
        PathBuf::from("/repo"),
        "local",
        "qwen",
    )))
}

fn submit(state: &mut TuiState, prompt: &str) {
    state.running = false;
    state.input = prompt.into();
    assert!(matches!(
        press(state, KeyCode::Enter),
        Action::Submit(submitted) if submitted == prompt
    ));
}

#[test]
fn submitted_prompts_are_recalled_newest_first_and_restore_the_draft() {
    let mut s = state();
    submit(&mut s, "first");
    submit(&mut s, "second");
    s.input.clear();
    s.cursor = 0;

    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "second");
    assert_eq!(s.history_index, Some(1));
    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "first");
    assert_eq!(s.history_index, Some(0));
    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "first", "oldest entry stays selected");

    press(&mut s, KeyCode::Down);
    assert_eq!(s.input, "second");
    press(&mut s, KeyCode::Down);
    assert!(s.input.is_empty());
    assert_eq!(s.history_index, None);
}

#[test]
fn browsing_history_preserves_an_existing_draft() {
    let mut s = state();
    submit(&mut s, "earlier prompt");
    s.input = "unfinished draft".into();
    s.cursor = s.input.chars().count();

    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "earlier prompt");
    press(&mut s, KeyCode::Down);
    assert_eq!(s.input, "unfinished draft");
    assert_eq!(s.cursor, s.input.chars().count());
}

#[test]
fn editing_a_recalled_prompt_leaves_history_mode() {
    let mut s = state();
    submit(&mut s, "old prompt");
    s.input.clear();
    s.cursor = 0;
    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "old prompt");
    press(&mut s, KeyCode::Char('!'));
    assert_eq!(s.history_index, None);
    assert_eq!(s.input, "old prompt!");
}

#[test]
fn commands_are_not_added_to_prompt_history() {
    let mut s = state();
    s.input = "/find nothing".into();
    press(&mut s, KeyCode::Enter);
    assert!(s.prompt_history.is_empty());

    s.input = "/help".into();
    press(&mut s, KeyCode::Enter);
    assert!(s.prompt_history.is_empty());
}

#[test]
fn consecutive_duplicates_are_not_recorded_twice() {
    let mut s = state();
    submit(&mut s, "again");
    submit(&mut s, "again");
    assert_eq!(s.prompt_history, vec!["again".to_string()]);
}

#[test]
fn multiline_input_does_not_trigger_history_navigation() {
    let mut s = state();
    submit(&mut s, "previous");
    s.input = "line one\nline two".into();
    let cursor = s.cursor;
    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "line one\nline two");
    assert_eq!(s.cursor, cursor);
    assert_eq!(s.history_index, None);
}

#[test]
fn session_user_entries_restore_prompt_history() {
    let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
    session.entries.push(SessionEntry::new(
        None,
        EntryKind::User {
            content: "restored question".into(),
        },
    ));
    session.entries.push(SessionEntry::new(
        None,
        EntryKind::Assistant {
            content: "answer".into(),
            tool_calls: Vec::new(),
        },
    ));
    session.entries.push(SessionEntry::new(
        None,
        EntryKind::User {
            content: "follow-up".into(),
        },
    ));
    let mut s = TuiState::from_session(&session);
    assert_eq!(
        s.prompt_history,
        vec!["restored question".to_string(), "follow-up".to_string()]
    );
    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "follow-up");
    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "restored question");
}

#[test]
fn persisted_metadata_history_takes_precedence_over_entries() {
    let mut meta = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
    meta.prompt_history = vec!["saved prompt".into(), "latest saved".into()];
    let mut session = Session::new(meta);
    session.entries.push(SessionEntry::new(
        None,
        EntryKind::User {
            content: "expanded skill body that should not replace metadata history".into(),
        },
    ));
    let mut s = TuiState::from_session(&session);
    assert_eq!(
        s.prompt_history,
        vec!["saved prompt".to_string(), "latest saved".to_string()]
    );
    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "latest saved");
}

#[test]
fn queued_prompts_enter_history_when_they_are_sent() {
    let mut s = state();
    s.running = true;
    s.input = "queued prompt".into();
    s.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
    assert!(s.prompt_history.is_empty());

    s.running = false;
    assert_eq!(s.pop_queued_prompt().as_deref(), Some("queued prompt"));
    assert_eq!(s.prompt_history, vec!["queued prompt".to_string()]);
}

#[test]
fn palette_navigation_keeps_priority_over_history() {
    let mut s = state();
    submit(&mut s, "previous");
    s.input = "/model".into();
    press(&mut s, KeyCode::Down);
    assert_ne!(s.input, "previous");
    assert_eq!(s.history_index, None);
}

#[test]
fn alt_up_focuses_tool_cards_even_when_history_exists() {
    let mut s = state();
    submit(&mut s, "previous");
    s.entries
        .push(TranscriptEntry::new(Speaker::Tool, "bash\necho hi"));
    s.input.clear();
    s.cursor = 0;

    alt(&mut s, KeyCode::Up);
    assert!(s.transcript_focus);
    assert_eq!(s.focused_entry, 1);
    assert!(s.input.is_empty());

    s.transcript_focus = false;
    press(&mut s, KeyCode::Up);
    assert_eq!(s.input, "previous");
}
