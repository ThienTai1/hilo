#![allow(unused_imports)]

use super::super::super::state::TuiState;
use crate::theme;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

const SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "Chat",
        &[
            (
                "/model [endpoint]",
                "pick a model or switch this session's endpoint",
            ),
            (
                "/server add <name> <ip>",
                "add an Ollama server IP (or /server rm <name>)",
            ),
            (
                "/mcp",
                "open shared Skills/MCP picker; Enter toggles MCP tools",
            ),
            (
                "/skills [name] [request]",
                "open the Skills picker, or run a discovered skill directly",
            ),
            (
                "/mcp setup <service>",
                "show setup notes for an MCP service",
            ),
            ("/mcp import-codex", "import MCP entries from Codex config"),
            (
                "/cd [path]",
                "switch project directory and start or restore its session",
            ),
            (
                "/subagent [--bg] [@endpoint[/model]] <prompt>",
                "run an isolated subagent (optionally in the background)",
            ),
            (
                "/tasks",
                "inspect, cancel, or clear background subagent tasks",
            ),
            ("/login [provider]", "sign in to a provider"),
            ("/logout [provider]", "remove a stored credential"),
            (
                "/compact [instructions]",
                "summarize active context into a note",
            ),
            (
                "/copy [entry | code [n]]",
                "copy the latest reply, code block, or a transcript entry",
            ),
            (
                "/diff [entry-number]",
                "open a tool diff in a scrollable view",
            ),
            (
                "/git",
                "show dirty state, changed/agent-edited files, and git diff (UI only)",
            ),
            (
                "/permissions",
                "inspect policy, session grants, and persistent permission rules",
            ),
            (
                "/status",
                "show session metrics, context usage, and live turn status",
            ),
            (
                "/trace",
                "watch live provider, stream, tool, and turn trace events",
            ),
            (
                "/find [text]",
                "search transcript text; n/N cycles matches, Esc clears",
            ),
            ("/clear", "clear visible transcript (history stays on disk)"),
            (
                "/reload",
                "rescan instruction files (AGENTS.md) and skills from disk",
            ),
            (
                "/init",
                "create a starter AGENTS.md from the project layout",
            ),
            (
                "/pin <path>",
                "include a repository file in project instructions",
            ),
            (
                "/unpin <path>",
                "remove a repository file from pinned instructions",
            ),
            (
                "/update",
                "pull the latest Hilo source and rebuild/replace the binary",
            ),
            (
                "/undo",
                "restore files changed in the previous turn (checkpoint)",
            ),
        ],
    ),
    (
        "Sessions",
        &[
            ("/new", "start a new session"),
            (
                "/resume [id|query]",
                "restore by id/prefix, search by text, or open the picker",
            ),
            ("/rename [title]", "edit the session title in a dialog"),
            ("/export [path]", "export the current session as JSON"),
            ("/import <path>", "import an archive as a new session"),
            ("/fork", "pick a message to fork from"),
            ("/fork <title>", "fork at the latest message with a title"),
            ("/fork --at <n> [title]", "fork through message n"),
        ],
    ),
    (
        "App",
        &[
            (
                "/settings",
                "edit runtime, permissions, theme colors, and server URL / IP",
            ),
            ("/help", "show this help"),
            ("/quit", "exit Hilo"),
        ],
    ),
    // Populated at render time from the live keybindings so shortcut rows
    // always match the current config.
    ("Keys", &[]),
    (
        "Tips",
        &[
            ("/", "command palette: Up/Down, Tab, Enter to run"),
            (
                "Composer",
                "@ completes project files; / completes commands and arguments",
            ),
            (
                "Tool cards",
                "Alt+Up/Down focuses cards; Enter/Space expands or collapses (or click)",
            ),
            (
                "Permissions",
                "/permissions edits policy toggles and revokes session grants",
            ),
            (
                "Diffs",
                "edit/write cards show the diff when expanded; d or /diff opens it",
            ),
            ("Small layouts", "header/footer compact; minimum 40×10"),
        ],
    ),
];

fn help_lines(s: &TuiState) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (index, (title, entries)) in SECTIONS.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled(
            (*title).to_string(),
            Style::default()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD),
        )));
        if *title == "Keys" {
            append_keys_section(&mut lines, s);
            continue;
        }
        for (command, description) in *entries {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {command:<23}"),
                    Style::default().fg(theme::body()),
                ),
                Span::styled(*description, Style::default().fg(theme::muted())),
            ]));
        }
    }
    lines
}

/// Append the Keys section, rendering the rebindable actions from the live
/// `[settings.keybindings]` values so shortcuts match the current config.
fn append_keys_section(lines: &mut Vec<Line<'static>>, s: &TuiState) {
    let bindings = &s.settings.values.keybindings;
    for (chord, description) in [
        (
            &bindings.search,
            "search the transcript (n/N cycle, Esc clears)",
        ),
        (&bindings.copy_latest, "copy latest reply or focused entry"),
        (
            &bindings.copy_code_block,
            "copy the newest fenced code block",
        ),
        (&bindings.toggle_reasoning, "toggle the reasoning view"),
        (&bindings.refresh, "refresh the screen"),
        (&bindings.interrupt, "interrupt a turn; quit when idle"),
    ] {
        lines.push(Line::from(vec![
            Span::styled(
                format!("  {:<23}", chord_label(chord)),
                Style::default().fg(theme::body()),
            ),
            Span::styled(description.to_string(), Style::default().fg(theme::muted())),
        ]));
    }
    for (key, description) in KEYS_FIXED {
        lines.push(Line::from(vec![
            Span::styled(format!("  {key:<23}"), Style::default().fg(theme::body())),
            Span::styled(description.to_string(), Style::default().fg(theme::muted())),
        ]));
    }
}

pub(crate) fn help(f: &mut Frame, area: Rect, s: &TuiState) {
    let width = area.width.min(88);
    let lines = help_lines(s);
    let height = (lines.len() as u16 + 3).min(area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(" Help  ·  ↑/↓ scroll  ·  Esc close ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let visible = inner.height as usize;
    let max_scroll = lines.len().saturating_sub(visible);
    let scroll = s.help_scroll.min(max_scroll);
    let visible_lines = lines
        .into_iter()
        .skip(scroll)
        .take(visible.max(1))
        .collect::<Vec<_>>();
    f.render_widget(
        Paragraph::new(visible_lines).wrap(Wrap { trim: false }),
        inner,
    );
}

/// Fixed (non-rebindable) key rows shown under the rebindable actions.
const KEYS_FIXED: &[(&str, &str)] = &[
    ("Enter", "send the message"),
    (
        "Up / Down",
        "recall earlier prompts (or tool cards with Alt)",
    ),
    ("Shift+Enter / Alt+Enter", "insert a newline"),
    (
        "Ctrl+Z / Ctrl+Shift+Z",
        "undo / redo composer edits (Ctrl+R redoes)",
    ),
    (
        "Ctrl/Alt+\u{2190} / \u{2192}",
        "move the composer cursor by word",
    ),
    (
        "Ctrl+Backspace / Delete",
        "delete previous / next word (Ctrl+W deletes backward)",
    ),
    (
        "Delete",
        "delete the character or paste block at the cursor",
    ),
    (
        "@file",
        "type @ to complete project files; Tab/Enter accepts",
    ),
    (
        "Tab",
        "complete the highlighted slash command or @file mention",
    ),
    (
        "Keybindings",
        "/settings \u{2192} Keybindings or [settings.keybindings]",
    ),
    (
        "Drag transcript",
        "select one or more messages; copy copies them",
    ),
    (
        "Paste",
        "multi-line paste is preserved; large pastes become expandable placeholders",
    ),
    (
        "/",
        "filter sessions by title, id, endpoint, or model in the picker",
    ),
    ("r", "rename the selected session from the picker"),
    ("d / Delete", "delete the selected session in the picker"),
    ("Esc", "close modal, clear input, or interrupt"),
];

/// Render a configured key chord as the user would type it.
fn chord_label(chord: &hilo_core::config::KeyChord) -> String {
    let mut label = String::new();
    if chord.control {
        label.push_str("Ctrl+");
    }
    if chord.alt {
        label.push_str("Alt+");
    }
    if chord.shift {
        label.push_str("Shift+");
    }
    let key = match chord.key.as_str() {
        "left" => "Left".to_string(),
        "right" => "Right".to_string(),
        "up" => "Up".to_string(),
        "down" => "Down".to_string(),
        "enter" => "Enter".to_string(),
        "esc" => "Esc".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Delete".to_string(),
        "tab" => "Tab".to_string(),
        "space" => "Space".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) if first.is_alphabetic() => {
                    first.to_uppercase().collect::<String>() + chars.as_str()
                }
                _ => other.to_string(),
            }
        }
    };
    label.push_str(&key);
    label
}

#[cfg(test)]
mod tests {
    use super::*;
    use hilo_core::config::KeyChord;
    use hilo_core::session::{Session, SessionMeta};
    use std::path::PathBuf;

    fn state() -> TuiState {
        TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "local",
            "qwen",
        )))
    }

    fn rendered(state: &TuiState) -> String {
        help_lines(state)
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn keys_section_renders_the_live_rebindable_chords() {
        let mut state = state();
        state.settings.values.keybindings.search = KeyChord::parse("alt+s").unwrap();
        let text = rendered(&state);
        assert!(text.contains("Alt+S"), "{text}");
        assert!(text.contains("search the transcript"), "{text}");
        assert!(text.contains("Keys"));
    }

    #[test]
    fn keys_section_reflects_default_chords() {
        let state = state();
        let text = rendered(&state);
        for chord in ["Ctrl+F", "Ctrl+Y", "Ctrl+G", "Ctrl+T", "Ctrl+L", "Ctrl+C"] {
            assert!(text.contains(chord), "missing {chord} in:\n{text}");
        }
        // The removed sidebar binding must not appear as a standalone row.
        assert!(
            !text.contains("  Ctrl+B "),
            "sidebar binding is gone: {text}"
        );
    }
}
