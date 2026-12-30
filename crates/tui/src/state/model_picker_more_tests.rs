//! Question, cancel, and remaining model picker state tests.

use super::test_support::{press, state};
use super::*;
use hilo_core::app::EndpointSummary;

#[test]
fn settings_save_shortcuts_return_the_edited_snapshot() {
    let mut state = state();
    state.settings.open = true;
    state.settings.values.max_turn_secs = 99;
    let ctrl_s = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(matches!(
        ctrl_s,
        Action::SaveSettings(values) if values.max_turn_secs == 99
    ));
    let plain_s = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
    assert!(matches!(
        plain_s,
        Action::SaveSettings(values) if values.max_turn_secs == 99
    ));
}

#[test]
fn escape_discards_unsaved_settings_edits() {
    let mut state = state();
    let original = state.settings.values.max_turn_secs;
    state.settings.open = true;
    state.settings.values.max_turn_secs = 999;
    press(&mut state, KeyCode::Esc);
    assert!(!state.settings.open);
    assert_eq!(state.settings.values.max_turn_secs, original);
}

#[test]
fn help_command_opens_the_reference_overlay_and_escape_closes_it() {
    let mut state = state();
    state.input = "/help".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.help_open);
    press(&mut state, KeyCode::Down);
    assert_eq!(state.help_scroll, 1);
    press(&mut state, KeyCode::Esc);
    assert!(!state.help_open);
}

#[test]
fn rename_command_opens_an_editable_dialog() {
    let mut state = state();
    state.session_title = Some("old".into());
    state.input = "/rename".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    let dialog = state.rename.as_ref().expect("rename dialog opens");
    assert_eq!(dialog.input, "old");
    assert_eq!(dialog.cursor, 3);

    press(&mut state, KeyCode::Backspace);
    press(&mut state, KeyCode::Backspace);
    press(&mut state, KeyCode::Backspace);
    for character in "new title".chars() {
        press(&mut state, KeyCode::Char(character));
    }
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::RenameSession(title) if title == "new title"
    ));
    assert!(state.rename.is_none());
}

#[test]
fn rename_dialog_can_be_cancelled_or_given_a_title_directly() {
    let mut state = state();
    state.session_title = Some("keep me".into());
    state.input = "/rename".into();
    press(&mut state, KeyCode::Enter);
    press(&mut state, KeyCode::Char('x'));
    press(&mut state, KeyCode::Esc);
    assert!(state.rename.is_none());
    assert_eq!(state.session_title.as_deref(), Some("keep me"));

    state.input = "/rename direct title".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::RenameSession(title) if title == "direct title"
    ));
    assert!(state.rename.is_none());
}

#[test]
fn auto_compaction_shows_status_and_a_divider_with_token_usage() {
    let mut state = state();
    state.running = true;
    state.apply_event(UiEvent::CompactionStarted);
    assert_eq!(state.status, "compacting…");

    state.apply_event(UiEvent::AutoCompactionFinished(CompactionOutcome {
        summary: "handoff".into(),
        entries_summarized: 7,
        usage: TokenUsage {
            input_tokens: Some(100_000),
            output_tokens: Some(1_000),
        },
    }));
    assert!(state.running, "the turn keeps running after compaction");
    assert_eq!(state.status, "working…");
    assert_eq!(state.context_tokens, None);
    let divider = state
        .entries
        .iter()
        .find(|entry| entry.speaker == Speaker::Divider)
        .expect("compaction divider");
    assert_eq!(divider.text, "Compaction - 100K in - 1K out");

    state.apply_event(UiEvent::AutoCompactionFailed("timeout".into()));
    assert_eq!(state.status, "auto-compact failed: timeout");
}

#[test]
fn compact_command_runs_and_renders_the_summary() {
    let mut state = state();
    state.input = "/compact keep auth notes".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::Compact(Some(instructions)) if instructions == "keep auth notes"
    ));
    assert!(
        !state.running,
        "the async app loop starts the compaction task"
    );
    state.start_compaction();
    assert!(state.running);
    state.finish_compaction(Ok(CompactionOutcome {
        summary: "auth refactor is staged".into(),
        entries_summarized: 4,
        usage: TokenUsage {
            input_tokens: Some(100_000),
            output_tokens: Some(1_000),
        },
    }));
    assert!(!state.running);
    assert_eq!(state.status, "context compacted");
    assert!(state.entries.iter().any(|entry| {
        entry.text.contains("4 entries summarized")
            && entry.text.contains("auth refactor is staged")
    }));
}

#[test]
fn compaction_failure_is_reported_without_a_summary() {
    let mut state = state();
    state.start_compaction();
    state.finish_compaction(Err(HiloError::Session("nothing new".into())));
    assert!(!state.running);
    assert!(state.status.contains("failed"));
    assert!(
        state
            .entries
            .iter()
            .any(|entry| entry.text.contains("nothing new"))
    );
}

#[test]
fn copy_command_copies_latest_reply_or_numbered_entry() {
    let mut state = state();
    state
        .entries
        .push(TranscriptEntry::new(Speaker::User, "question"));
    state
        .entries
        .push(TranscriptEntry::new(Speaker::Assistant, "answer"));
    state
        .entries
        .push(TranscriptEntry::new(Speaker::Reasoning, "private"));

    state.input = "/copy".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::Copy(text) if text == "answer"
    ));

    state.input = "/copy 1".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::Copy(text) if text == "question"
    ));

    state.input = "/copy 99".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.status.contains("out of range"));

    state.input.clear();
    let ctrl_y = state.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
    assert!(matches!(ctrl_y, Action::Copy(text) if text == "answer"));
}

#[test]
fn copy_code_block_uses_shortcut_and_code_argument() {
    let mut state = state();
    state.entries.push(TranscriptEntry::new(
        Speaker::Assistant,
        "first\n```rust\nlet a = 1;\n```\nsecond\n```sh\necho hi\n```",
    ));

    let copied = state.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
    assert!(matches!(copied, Action::Copy(text) if text == "echo hi"));

    state.input = "/copy code 2".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::Copy(text) if text == "let a = 1;"
    ));

    state.input = "/copy code 9".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.status.contains("out of range"));

    // An in-progress streaming block counts as the newest block.
    state.streaming = "```json\n{\"a\": 1}\n```".into();
    let copied = state.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
    assert!(matches!(copied, Action::Copy(text) if text == "{\"a\": 1}"));
}

#[test]
fn rendered_keybindings_drive_dispatch_and_settings_rejects_duplicates() {
    let mut state = state();
    state.entries.push(TranscriptEntry::new(
        Speaker::Assistant,
        "```txt\ncode\n```",
    ));
    state.settings.values.keybindings.copy_code_block = KeyChord::parse("alt+g").unwrap();
    let old = state.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
    assert!(!matches!(old, Action::Copy(_)));
    let rebound = state.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT));
    assert!(matches!(rebound, Action::Copy(text) if text == "code"));

    state.settings.open = true;
    state.settings.selected = state
        .settings
        .rows()
        .iter()
        .position(|row| row.label == "key: copy latest reply")
        .unwrap();
    press(&mut state, KeyCode::Enter);
    assert_eq!(state.settings.editing.as_deref(), Some("ctrl+y"));
    // Duplicate of the interrupt binding is rejected without changing it.
    state.settings.editing = Some("ctrl+c".into());
    press(&mut state, KeyCode::Enter);
    assert!(state.settings.editing.is_some());
    assert_eq!(
        state.settings.values.keybindings.copy_latest.to_string(),
        "ctrl+y"
    );
    assert!(
        state
            .settings
            .status
            .as_deref()
            .unwrap_or("")
            .contains("both use")
    );
    state.settings.editing = Some("alt+y".into());
    press(&mut state, KeyCode::Enter);
    assert!(state.settings.editing.is_none());
    assert_eq!(
        state.settings.values.keybindings.copy_latest.to_string(),
        "alt+y"
    );
}

#[test]
fn resume_command_opens_the_picker_and_resume_with_argument_resumes() {
    let mut state = state();
    state.input = "/resume".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::OpenSessions
    ));
    state.input = "/resume abc123".into();
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::ResumeSession(id) if id == "abc123")
    );
}

#[test]
fn copy_in_transcript_focus_copies_the_focused_entry() {
    let mut state = state();
    state
        .entries
        .push(TranscriptEntry::new(Speaker::Tool, "bash\necho hi"));
    state.transcript_focus = true;
    state.focused_entry = 0;
    let key = state.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
    assert!(matches!(key, Action::Copy(text) if text == "bash\necho hi"));
}

#[test]
fn context_window_event_only_applies_to_the_active_model() {
    let mut state = state();
    state.apply_event(UiEvent::ContextWindow {
        endpoint: "local".into(),
        model: "qwen".into(),
        window: Some(131_072),
    });
    assert_eq!(state.context_window, Some(131_072));
    state.apply_event(UiEvent::ContextWindow {
        endpoint: "other".into(),
        model: "qwen".into(),
        window: Some(8_192),
    });
    assert_eq!(state.context_window, Some(131_072));
}

#[test]
fn context_window_follows_the_active_endpoint() {
    let mut state = state();
    state.configure(
        vec![EndpointSummary {
            name: "cloud".into(),
            provider: "openai".into(),
            model: "gpt-4o-mini".into(),
            thinking: false,
            context_window: Some(128_000),
            pricing: None,
        }],
        state.settings.values.clone(),
    );
    assert_eq!(state.context_window, None);
    state.endpoint = "cloud".into();
    state.sync_context_window();
    assert_eq!(state.context_window, Some(128_000));
}

#[test]
fn tool_results_start_collapsed_and_keep_their_diff_for_expansion() {
    let mut state = state();
    state.start_tool("call_1", "edit", r#"{"path":"a.rs"}"#);
    state.start_tool("call_2", "bash", r#"{"command":"echo hi"}"#);

    state.finish_tool(
        "call_1",
        "edit",
        false,
        "Replaced 1 occurrence(s) in a.rs",
        Some("--- a/a.rs\n+++ b/a.rs\n-old\n+new".into()),
    );
    state.finish_tool("call_2", "bash", false, "$ echo hi\n[exit 0]\nhi", None);

    let edit = state
        .entries
        .iter()
        .find(|entry| entry.tool_call_id.as_deref() == Some("call_1"))
        .unwrap();
    assert!(!edit.expanded, "an edit with a diff starts collapsed");
    assert!(edit.diff_detail().unwrap().contains("+new"));

    let bash = state
        .entries
        .iter()
        .find(|entry| entry.tool_call_id.as_deref() == Some("call_2"))
        .unwrap();
    assert!(!bash.expanded, "tools without a diff stay collapsed");
}

fn two_question_request() -> QuestionRequest {
    use hilo_core::interaction::{QuestionOption, UserQuestion};
    QuestionRequest::new(vec![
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
        },
        UserQuestion {
            header: "Features".into(),
            question: "Which features?".into(),
            options: vec![
                QuestionOption {
                    label: "Auth".into(),
                    description: None,
                },
                QuestionOption {
                    label: "Billing".into(),
                    description: None,
                },
            ],
            multi_select: true,
            allow_custom: true,
        },
    ])
}

#[tokio::test]
async fn question_modal_answers_single_multi_and_custom_follow_up() {
    let mut state = state();
    let request = two_question_request();
    let request_id = request.id.clone();
    let (respond, rx) = oneshot::channel();
    state.open_question(request, respond);
    assert!(state.question.is_some());
    assert!(
        state.suggestions().is_empty(),
        "other UI suggestions stay hidden behind the question modal"
    );

    // Question 1: choose SQLite with Enter, advancing to question 2.
    press(&mut state, KeyCode::Enter);
    assert_eq!(state.question.as_ref().unwrap().index, 1);

    // Question 2: toggle Billing with space, add a custom follow-up,
    // then confirm with Right.
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Char(' '));
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Enter);
    assert!(state.question.as_ref().unwrap().editing);
    for ch in "keep it simple".chars() {
        press(&mut state, KeyCode::Char(ch));
    }
    press(&mut state, KeyCode::Backspace);
    for ch in "e".chars() {
        press(&mut state, KeyCode::Char(ch));
    }
    press(&mut state, KeyCode::Enter);
    assert!(!state.question.as_ref().unwrap().editing);
    press(&mut state, KeyCode::Right);
    assert!(state.question.is_none());

    let response = rx.await.unwrap().expect("submitted response");
    assert_eq!(response.answers[0].selected, vec!["SQLite"]);
    assert_eq!(response.answers[0].custom, None);
    assert_eq!(response.answers[1].selected, vec!["Billing"]);
    assert_eq!(
        response.answers[1].custom.as_deref(),
        Some("keep it simple")
    );
    assert_ne!(request_id, "");
}

#[tokio::test]
async fn question_modal_supports_a_custom_only_answer() {
    let mut state = state();
    let request = QuestionRequest::new(vec![hilo_core::interaction::UserQuestion {
        header: "Database".into(),
        question: "Which database?".into(),
        options: vec![
            hilo_core::interaction::QuestionOption {
                label: "SQLite".into(),
                description: None,
            },
            hilo_core::interaction::QuestionOption {
                label: "PostgreSQL".into(),
                description: None,
            },
        ],
        multi_select: false,
        allow_custom: true,
    }]);
    let (respond, rx) = oneshot::channel();
    state.open_question(request, respond);
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Enter);
    for ch in "MySQL".chars() {
        press(&mut state, KeyCode::Char(ch));
    }
    press(&mut state, KeyCode::Enter);
    assert!(state.question.is_none());
    let response = rx.await.unwrap().expect("submitted response");
    assert!(response.answers[0].selected.is_empty());
    assert_eq!(response.answers[0].custom.as_deref(), Some("MySQL"));
}

#[tokio::test]
async fn question_modal_escape_dismisses_and_question_closed_clears_it() {
    let mut state = state();
    let request = two_question_request();
    let (respond, rx) = oneshot::channel();
    state.open_question(request, respond);
    press(&mut state, KeyCode::Esc);
    assert!(state.question.is_none());
    assert!(rx.await.unwrap().is_none());

    let request = two_question_request();
    let request_id = request.id.clone();
    let (respond, _rx) = oneshot::channel();
    state.open_question(request, respond);
    state.apply_event(UiEvent::QuestionClosed { request_id });
    assert!(state.question.is_none());
}

#[tokio::test]
async fn question_modal_ctrl_c_interrupts_the_turn() {
    let mut state = state();
    state.running = true;
    let (respond, _rx) = oneshot::channel();
    state.open_question(two_question_request(), respond);
    let action = state.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(matches!(action, Action::Interrupt));
}

#[test]
fn esc_twice_cancels_a_running_tool() {
    let mut state = state();
    state.running = true;
    state.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
    assert!(state.tool_running());

    assert!(matches!(press(&mut state, KeyCode::Esc), Action::None));
    assert!(state.cancel_armed, "first Esc only arms the cancel prompt");
    assert!(state.tool_running(), "tool keeps running after first Esc");

    assert!(matches!(
        press(&mut state, KeyCode::Esc),
        Action::CancelTool
    ));
    assert!(
        !state.cancel_armed,
        "cancel prompt disarms after confirming"
    );
}

#[test]
fn another_key_disarms_the_cancel_prompt() {
    let mut state = state();
    state.running = true;
    state.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
    press(&mut state, KeyCode::Esc);
    assert!(state.cancel_armed);

    press(&mut state, KeyCode::Char('x'));
    assert!(!state.cancel_armed);

    assert!(matches!(press(&mut state, KeyCode::Esc), Action::None));
    assert!(state.cancel_armed, "Esc starts the confirmation again");
}

#[test]
fn esc_twice_interrupts_a_streaming_turn() {
    let mut state = state();
    state.running = true;
    state.input = "next prompt".into();
    assert!(matches!(press(&mut state, KeyCode::Esc), Action::None));
    assert!(state.cancel_armed);
    assert!(!state.cancel_tool_armed);
    assert_eq!(state.input, "next prompt", "arming keeps the draft");

    assert!(matches!(press(&mut state, KeyCode::Esc), Action::Interrupt));
    assert!(!state.cancel_armed);
}

#[test]
fn esc_clears_input_when_idle() {
    let mut state = state();
    state.input = "draft".into();
    assert!(matches!(press(&mut state, KeyCode::Esc), Action::None));
    assert!(!state.cancel_armed);
    assert!(state.input.is_empty(), "idle Esc still clears input");
}

#[test]
fn armed_tool_cancel_keeps_its_target_if_a_tool_starts_mid_confirmation() {
    let mut state = state();
    state.running = true;
    press(&mut state, KeyCode::Esc);
    assert!(state.cancel_armed);
    assert!(!state.cancel_tool_armed);

    state.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
    assert!(matches!(press(&mut state, KeyCode::Esc), Action::Interrupt));
}

#[test]
fn tool_completion_disarms_the_cancel_prompt() {
    let mut state = state();
    state.running = true;
    state.start_tool("call_1", "bash", r#"{"command":"sleep 10"}"#);
    press(&mut state, KeyCode::Esc);
    assert!(state.cancel_armed);
    state.finish_tool("call_1", "bash", false, "done", None);
    assert!(!state.cancel_armed);
}

#[test]
fn settings_cycles_thinking_effort_between_default_low_high_max() {
    let mut state = state();
    state.settings.open = true;
    state.settings.selected = state
        .settings
        .rows()
        .iter()
        .position(|row| row.label == "thinking effort (endpoint)")
        .expect("thinking effort row");
    assert_eq!(state.settings.values.thinking_effort, None);

    press(&mut state, KeyCode::Enter);
    assert_eq!(
        state.settings.values.thinking_effort.as_deref(),
        Some("low")
    );
    press(&mut state, KeyCode::Enter);
    assert_eq!(
        state.settings.values.thinking_effort.as_deref(),
        Some("high")
    );
    press(&mut state, KeyCode::Enter);
    assert_eq!(
        state.settings.values.thinking_effort.as_deref(),
        Some("max")
    );
    press(&mut state, KeyCode::Enter);
    assert_eq!(state.settings.values.thinking_effort, None);
}
