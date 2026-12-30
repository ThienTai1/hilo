//! Model picker, modal, settings, copy, and compaction state tests.

use super::settings::Field;
use super::test_support::{press, state};
use super::*;

#[test]
fn model_command_opens_picker_with_active_endpoint_selected() {
    let mut state = state();
    state.input = "/model".into();
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::LoadModels(name) if name == "local")
    );
    assert!(state.model_picker_open);
    assert_eq!(state.model_picker_selected, 0);
}

#[test]
fn picker_navigation_selects_endpoint_without_submitting_to_model() {
    let mut state = state();
    state.model_picker_open = true;
    press(&mut state, KeyCode::Down);
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::SelectModel(name) if name == "llama3")
    );
    assert!(!state.model_picker_open);
}

#[test]
fn picker_navigation_uses_model_count() {
    let mut state = state();
    state.models = vec!["one".into(), "two".into(), "three".into(), "four".into()];
    state.model_picker_open = true;
    for _ in 0..5 {
        press(&mut state, KeyCode::Down);
    }
    assert_eq!(state.model_picker_selected, 3);
    press(&mut state, KeyCode::Up);
    assert_eq!(state.model_picker_selected, 2);
}

#[test]
fn login_command_leaves_busy_flag_to_the_handler() {
    let mut state = state();
    state.input = "/login claude".into();
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::Login(Some(provider)) if provider == "claude")
    );
    assert!(!state.auth_busy);
}

#[test]
fn escape_closes_picker_and_named_model_still_switches_directly() {
    let mut state = state();
    state.model_picker_open = true;
    press(&mut state, KeyCode::Esc);
    assert!(!state.model_picker_open);
    state.input = "/model cloud".into();
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::SwitchModel(name) if name == "cloud")
    );
}

#[test]
fn attempt_discarded_removes_only_inflight_partial_output() {
    let mut state = state();
    state
        .entries
        .push(TranscriptEntry::new(Speaker::User, "hi"));
    state
        .entries
        .push(TranscriptEntry::new(Speaker::Assistant, "earlier reply"));

    state.apply_event(UiEvent::Reasoning("stale reasoning".into()));
    state.apply_event(UiEvent::Text("stale partial".into()));
    assert_eq!(state.streaming, "stale partial");
    assert_eq!(state.entries.len(), 3, "reasoning was flushed as an entry");

    state.apply_event(UiEvent::AttemptDiscarded);
    assert_eq!(state.streaming, "");
    assert_eq!(state.reasoning, "");
    assert_eq!(
        state.entries.len(),
        2,
        "trailing in-flight reasoning is removed but earlier complete entries remain"
    );
    assert_eq!(state.entries[1].text, "earlier reply");

    state.apply_event(UiEvent::Reasoning("fresh reasoning".into()));
    state.apply_event(UiEvent::Text("fresh answer".into()));
    assert_eq!(state.streaming, "fresh answer");
    assert_eq!(state.entries.len(), 3);
    assert_eq!(state.entries[2].speaker, Speaker::Reasoning);
    assert_eq!(state.entries[2].text, "fresh reasoning");
}

#[test]
fn duplicate_reasoning_is_removed_without_clearing_the_answer() {
    let mut state = state();
    state.apply_event(UiEvent::Reasoning("same answer".into()));
    state.apply_event(UiEvent::Text("same answer".into()));
    assert_eq!(state.entries.len(), 1);
    assert_eq!(state.entries[0].speaker, Speaker::Reasoning);

    state.apply_event(UiEvent::ReasoningDiscarded);
    assert!(state.entries.is_empty());
    assert_eq!(state.reasoning, "");
    assert_eq!(state.streaming, "same answer");
}

#[test]
fn restores_saved_history_without_duplicate_reasoning() {
    let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
    session.entries.push(hilo_core::session::SessionEntry::new(
        None,
        EntryKind::Reasoning {
            content: "same answer".into(),
        },
    ));
    session.entries.push(hilo_core::session::SessionEntry::new(
        None,
        EntryKind::Assistant {
            content: "same answer".into(),
            tool_calls: Vec::new(),
        },
    ));
    session.entries.push(hilo_core::session::SessionEntry::new(
        None,
        EntryKind::Reasoning {
            content: "distinct reasoning".into(),
        },
    ));
    session.entries.push(hilo_core::session::SessionEntry::new(
        None,
        EntryKind::Assistant {
            content: "answer".into(),
            tool_calls: Vec::new(),
        },
    ));

    let state = TuiState::from_session(&session);
    let speakers: Vec<Speaker> = state.entries.iter().map(|entry| entry.speaker).collect();
    assert_eq!(
        speakers,
        vec![Speaker::Assistant, Speaker::Reasoning, Speaker::Assistant]
    );
}

#[test]
fn usage_events_track_context_and_turn_totals() {
    let mut state = state();
    state.apply_event(UiEvent::Usage(TokenUsage {
        input_tokens: Some(1_200),
        output_tokens: Some(80),
    }));
    state.apply_event(UiEvent::Usage(TokenUsage {
        input_tokens: Some(2_000),
        output_tokens: Some(120),
    }));
    assert_eq!(state.context_tokens, Some(2_000));
    assert_eq!(state.turn_usage.input_tokens, Some(3_200));
    assert_eq!(state.turn_usage.output_tokens, Some(200));
}

#[test]
fn finish_uses_outcome_totals_for_status_and_runtime() {
    let mut state = state();
    state.running = true;
    state.turn_started = Some(Instant::now());
    state.finish(Ok(TurnOutcome {
        text: "done".into(),
        tool_calls: 2,
        usage: TokenUsage {
            input_tokens: Some(500),
            output_tokens: Some(40),
        },
        total_usage: TokenUsage {
            input_tokens: Some(900),
            output_tokens: Some(60),
        },
        context_tokens: Some(500),
        elapsed: Duration::from_millis(2_400),
    }));
    assert!(!state.running);
    assert_eq!(state.context_tokens, Some(500));
    assert_eq!(state.turn_usage.output_tokens, Some(60));
    assert_eq!(state.turn_elapsed, Some(Duration::from_millis(2_400)));
    assert!(state.status.contains("2 tool call(s)"));
    assert!(state.status.contains("2.4s"));
}

#[test]
fn restores_saved_history_into_the_transcript() {
    let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
    let first = hilo_core::session::SessionEntry::new(
        None,
        EntryKind::User {
            content: "question".into(),
        },
    );
    let second = hilo_core::session::SessionEntry::new(
        Some(first.id.clone()),
        EntryKind::Assistant {
            content: "answer".into(),
            tool_calls: Vec::new(),
        },
    );
    session.entries = vec![first, second];
    let state = TuiState::from_session(&session);
    assert_eq!(state.entries.len(), 2);
    assert_eq!(state.entries[0].speaker, Speaker::User);
    assert_eq!(state.entries[0].text, "question");
    assert_eq!(state.entries[1].speaker, Speaker::Assistant);
    assert_eq!(state.entries[1].text, "answer");
}

#[test]
fn session_picker_moves_selection_and_resumes() {
    let mut state = state();
    let mut older = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
    older.id = "aaaa1111".into();
    let mut newer = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
    newer.id = "bbbb2222".into();
    state.open_session_picker(vec![newer, older]);
    assert!(state.session_picker_open);
    press(&mut state, KeyCode::Down);
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::ResumeSession(id) if id == "aaaa1111")
    );
    assert!(!state.session_picker_open);
}

#[test]
fn fork_command_opens_picker_or_targets_a_message() {
    let mut state = state();
    state.input = "/fork".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::OpenForkPicker
    ));
    state.input = "/fork try again".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::ForkSession(Some(title)) if title == "try again"
    ));
    state.input = "/fork --at 3 retry".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::ForkSessionAt { entry_index: 2, title: Some(title) } if title == "retry"
    ));
    state.input = "/fork --at nope".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.status.contains("usage"));
}

#[test]
fn fork_picker_selects_a_specific_persisted_entry() {
    let mut session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
    let mut entries = Vec::new();
    let first = hilo_core::session::SessionEntry::new(
        None,
        EntryKind::User {
            content: "first question".into(),
        },
    );
    let second = hilo_core::session::SessionEntry::new(
        Some(first.id.clone()),
        EntryKind::Assistant {
            content: "second answer".into(),
            tool_calls: Vec::new(),
        },
    );
    entries.push(first);
    entries.push(second);
    session.entries = entries;

    let fork_entries = ForkEntry::from_session(&session);
    assert_eq!(fork_entries.len(), 2);
    assert_eq!(fork_entries[0].role, "user");
    assert_eq!(fork_entries[1].role, "assistant");

    let mut state = TuiState::from_session(&session);
    state.open_fork_picker(fork_entries);
    assert_eq!(state.fork_picker_selected, 1);
    press(&mut state, KeyCode::Up);
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::ForkSessionAt {
            entry_index: 0,
            title: None
        }
    ));
    assert!(!state.fork_picker_open);

    state.open_fork_picker(ForkEntry::from_session(&session));
    press(&mut state, KeyCode::Esc);
    assert!(!state.fork_picker_open);
}

#[test]
fn session_picker_delete_requires_confirmation_and_protects_active() {
    let mut state = state();
    let mut active = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
    active.id = format!("{}full", state.session_id);
    let mut older = SessionMeta::new(PathBuf::from("/repo"), "local", "qwen");
    older.id = "aaaa1111".into();
    state.open_session_picker(vec![active, older]);

    press(&mut state, KeyCode::Char('d'));
    assert!(state.session_delete_confirm.is_none());
    assert!(state.status.contains("active session"));

    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Char('d'));
    assert_eq!(state.session_delete_confirm.as_deref(), Some("aaaa1111"));
    press(&mut state, KeyCode::Esc);
    assert!(state.session_delete_confirm.is_none());

    press(&mut state, KeyCode::Char('d'));
    assert!(
        matches!(press(&mut state, KeyCode::Char('y')), Action::DeleteSession(id) if id == "aaaa1111")
    );
    assert!(state.session_delete_confirm.is_none());
}

#[test]
fn settings_modal_toggles_and_cycles_display_options() {
    let mut state = state();
    state.input = "/settings".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.settings.open);
    assert_eq!(
        state.settings.rows().len(),
        Field::ALL.len(),
        "settings modal should render every field"
    );
    assert_eq!(state.settings.rows()[0].kind, SettingKind::Text);

    press(&mut state, KeyCode::Down);
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.settings.values.thinking);
    // The thinking-effort choice row sits directly after the thinking toggle.
    press(&mut state, KeyCode::Down);
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(
        state.settings.values.thinking_effort.as_deref(),
        Some("low")
    );
    press(&mut state, KeyCode::Down);
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(
        state.settings.values.tool_mode,
        hilo_core::config::ToolMode::Code
    );
    press(&mut state, KeyCode::Down);
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.settings.values.theme, hilo_core::config::Theme::Light);
    press(&mut state, KeyCode::Left);
    assert_eq!(state.settings.values.theme, hilo_core::config::Theme::Dark);
}

#[test]
fn reload_command_requests_a_resource_rescan_without_arguments() {
    let mut state = state();
    state.status.clear();
    state.input = "/reload".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::ReloadResources
    ));
    assert!(state.status.is_empty());

    state.input = "/reload extra".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.status, "usage: /reload");
}

#[test]
fn skills_command_opens_picker_or_runs_a_named_skill() {
    let mut state = state();
    state.skill_commands = vec![
        ("rust-review".into(), "Review Rust changes.".into()),
        ("rust-test".into(), "Write tests.".into()),
    ];
    state.input = "/skills".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::McpCatalog
    ));
    assert!(state.resource_skills_tab);

    state.input = "/skills rust-review inspect this".into();
    assert!(matches!(
        press(&mut state, KeyCode::Enter),
        Action::Submit(prompt) if prompt == "/skills rust-review inspect this"
    ));

    state.input = "/skills ru".into();
    let suggestions = state.suggestions();
    assert_eq!(suggestions.len(), 2);
    assert_eq!(suggestions[0].label, "/skills rust-review");
    assert_eq!(suggestions[0].completion, "/skills rust-review ");
}

#[test]
fn skills_picker_inserts_the_skills_command() {
    let mut state = state();
    state.skill_commands = vec![("rust-review".into(), "Review Rust changes.".into())];
    state.input = "/skills".into();
    press(&mut state, KeyCode::Enter);
    state.apply_event(UiEvent::McpCatalog(Ok(Vec::new())));
    assert!(state.mcp_open);
    press(&mut state, KeyCode::Enter);
    assert_eq!(state.input, "/skills rust-review ");
    assert!(!state.mcp_open);
}

#[test]
fn approval_closed_clears_only_the_matching_prompt() {
    let mut state = state();
    let info = |id: &str| ApprovalInfo {
        request_id: id.into(),
        tool_name: "bash".into(),
        risk: "Shell".into(),
        summary: "run shell command: git push".into(),
        arguments: "{}".into(),
        ui_detail: None,
        working_dir: "/repo".into(),
    };
    let (respond, _rx) = tokio::sync::oneshot::channel();
    state.pending = Some(PendingApproval {
        info: info("approval_1"),
        respond,
    });
    state.apply_event(UiEvent::ApprovalClosed {
        request_id: "approval_other".into(),
    });
    assert!(state.pending.is_some());
    state.apply_event(UiEvent::ApprovalClosed {
        request_id: "approval_1".into(),
    });
    assert!(state.pending.is_none());
}

#[test]
fn git_command_opens_the_git_modal_only_without_arguments() {
    let mut state = state();
    state.input = "/git".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::OpenGit));

    state.input = "/git status".into();
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.status, "usage: /git");
}

#[test]
fn tool_results_record_agent_edited_files_for_the_ui_only() {
    let mut state = state();
    state.apply_event(UiEvent::ToolStart {
        id: "call-1".into(),
        name: "edit".into(),
        args: "{}".into(),
        scope: ToolScope::root(),
    });
    state.apply_event(UiEvent::ToolResult {
        id: "call-1".into(),
        name: "edit".into(),
        is_error: false,
        preview: "ok".into(),
        ui_detail: Some("--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-old\n+new\n".into()),
        scope: ToolScope::root(),
    });
    state.apply_event(UiEvent::ToolResult {
        id: "call-2".into(),
        name: "write".into(),
        is_error: false,
        preview: "ok".into(),
        ui_detail: Some("--- /dev/null\n+++ b/tests/new.rs\n@@ -0,0 +1 @@\n+new\n".into()),
        scope: ToolScope::root(),
    });
    assert_eq!(state.agent_files, vec!["src/a.rs", "tests/new.rs"]);

    state.record_agent_files("--- a/src/a.rs\n+++ b/src/a.rs\n");
    assert_eq!(state.agent_files.len(), 2);
}

#[test]
fn git_modal_scrolls_closes_and_copies_status_and_diff() {
    let mut state = state();
    state.git_modal = Some(GitModal {
        status: Some(hilo_core::project::git::GitStatus {
            dirty: true,
            files: vec![hilo_core::project::git::GitFileChange {
                status: " M".into(),
                path: "src/a.rs".into(),
                original_path: None,
            }],
        }),
        diff: "--- a/src/a.rs\n+++ b/src/a.rs\n@@\n+x\n".into(),
        agent_files: vec!["src/a.rs".into()],
        scroll: 0,
    });
    press(&mut state, KeyCode::Down);
    assert_eq!(state.git_modal.as_ref().unwrap().scroll, 1);
    press(&mut state, KeyCode::PageUp);
    assert_eq!(state.git_modal.as_ref().unwrap().scroll, 0);
    let copied = state.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
    assert!(matches!(
        copied,
        Action::Copy(text)
            if text.contains("src/a.rs")
                && text.contains("Agent-edited files")
                && text.contains("+x")
    ));
    press(&mut state, KeyCode::Esc);
    assert!(state.git_modal.is_none());
}

#[test]
fn apply_resources_refreshes_skill_commands_and_context_files() {
    let mut state = state();
    let resources = hilo_core::resources::ProjectResources {
        instructions: Some("Use tabs.".into()),
        sources: vec![PathBuf::from("/repo/AGENTS.md")],
        skills: vec![hilo_core::resources::Skill {
            name: "rust-review".into(),
            description: "Review Rust changes.".into(),
            path: PathBuf::from("/repo/.agents/skills/rust-review/SKILL.md"),
            disable_model_invocation: false,
        }],
    };
    state.apply_resources(&resources);
    assert_eq!(state.context_files, vec!["AGENTS.md".to_string()]);
    assert_eq!(
        state.skill_commands,
        vec![("rust-review".into(), "Review Rust changes.".into())]
    );
}

#[test]
fn text_setting_accepts_remote_ollama_ip_and_rejects_empty_value() {
    let mut state = state();
    state.input = "/settings".into();
    press(&mut state, KeyCode::Enter);
    assert_eq!(state.settings.selected, 0);
    assert_eq!(state.settings.rows()[0].label, "server URL / IP (endpoint)");

    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert_eq!(state.settings.editing.as_deref(), Some(""));
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.settings.editing.is_some());
    assert!(state.settings.status.is_some());

    for character in "192.168.1.50".chars() {
        press(&mut state, KeyCode::Char(character));
    }
    assert_eq!(state.settings.editing.as_deref(), Some("192.168.1.50"));
    assert!(matches!(press(&mut state, KeyCode::Enter), Action::None));
    assert!(state.settings.editing.is_none());
    assert_eq!(state.settings.values.base_url, "192.168.1.50");

    // Ctrl+S while editing commits the URL before returning the snapshot.
    press(&mut state, KeyCode::Enter);
    for character in "http://gpu.local:11434".chars() {
        press(&mut state, KeyCode::Char(character));
    }
    let saved = state.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(matches!(
        saved,
        Action::SaveSettings(values) if values.base_url == "http://gpu.local:11434"
    ));

    // Esc cancels the field edit and leaves the committed URL untouched.
    press(&mut state, KeyCode::Enter);
    for character in "10.0.0.1".chars() {
        press(&mut state, KeyCode::Char(character));
    }
    press(&mut state, KeyCode::Esc);
    assert!(state.settings.editing.is_none());
    assert_eq!(state.settings.values.base_url, "http://gpu.local:11434");

    // Ctrl+U clears an in-progress edit.
    press(&mut state, KeyCode::Enter);
    press(&mut state, KeyCode::Char('1'));
    let _ = state.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(state.settings.editing.as_deref(), Some(""));
}

#[test]
fn numeric_setting_edit_validates_before_committing() {
    let mut state = state();
    state.settings.open = true;
    state.settings.selected = state
        .settings
        .rows()
        .iter()
        .position(|row| row.label == "max tool iterations per turn (0 = unlimited)")
        .unwrap();
    press(&mut state, KeyCode::Enter);
    assert_eq!(state.settings.editing.as_deref(), Some("0"));
    state.settings.editing = Some("nope".into());
    press(&mut state, KeyCode::Enter);
    assert!(state.settings.editing.is_some());
    assert!(state.settings.status.is_some());
    state.settings.editing = Some("7".into());
    press(&mut state, KeyCode::Enter);
    assert!(state.settings.editing.is_none());
    assert_eq!(state.settings.values.max_tool_iterations, 7);
}

#[test]
fn picker_cycles_endpoints_and_reloads_their_models() {
    let mut state = state();
    state.input = "/model".into();
    press(&mut state, KeyCode::Enter);
    assert!(state.model_picker_open);
    assert_eq!(state.model_picker_endpoint_name(), "local");

    // Tab advances to the next configured endpoint and asks for its models.
    assert!(matches!(press(&mut state, KeyCode::Tab), Action::LoadModels(name) if name == "cloud"));
    assert_eq!(state.model_picker_endpoint_name(), "cloud");
    assert!(state.models_loading);
    assert!(state.models.is_empty());

    // Wrapping forward from the last endpoint returns to the first.
    assert!(matches!(press(&mut state, KeyCode::Tab), Action::LoadModels(name) if name == "local"));
    assert_eq!(state.model_picker_endpoint_name(), "local");

    // Left goes backwards as well.
    assert!(
        matches!(press(&mut state, KeyCode::Left), Action::LoadModels(name) if name == "cloud")
    );
}

#[test]
fn picker_enter_on_another_endpoint_switches_endpoint() {
    let mut state = state();
    state.input = "/model".into();
    press(&mut state, KeyCode::Enter);
    press(&mut state, KeyCode::Tab);
    state.models = vec!["gpt-4o-mini".into()];
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::SwitchModel(name) if name == "cloud")
    );
    assert!(!state.model_picker_open);
}

#[test]
fn picker_enter_on_active_endpoint_selects_its_model() {
    let mut state = state();
    state.input = "/model".into();
    press(&mut state, KeyCode::Enter);
    assert!(
        matches!(press(&mut state, KeyCode::Enter), Action::SelectModel(name) if name == "qwen2.5")
    );
    assert!(!state.model_picker_open);
}

#[test]
fn model_list_failure_is_reported_as_a_status_notice() {
    let mut state = state();
    state.open_model_picker();
    let error = hilo_core::HiloError::Provider("missing API key".into());
    state.apply_event(UiEvent::Models(Err(error)));
    assert!(state.models_error.is_some());
    assert!(
        state.status.contains("model list unavailable") && state.status.contains("missing API key"),
        "status should surface the failure: {}",
        state.status
    );
}
