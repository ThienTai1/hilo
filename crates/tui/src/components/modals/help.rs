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
            ("/reasoning", "toggle the reasoning view (Ctrl+T)"),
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
            ("/sessions", "pick a saved session to restore"),
            (
                "/sessions <query>",
                "full-text search saved sessions by message content",
            ),
            ("/resume [id]", "restore by id/prefix, or open the picker"),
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
    (
        "Keys",
        &[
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
            ("Ctrl/Alt+← / →", "move the composer cursor by word"),
            (
                "Ctrl+Backspace / Delete",
                "delete previous / next word (Ctrl+W deletes backward)",
            ),
            (
                "Delete",
                "delete the character or paste block at the cursor",
            ),
            ("Ctrl+C", "interrupt a turn; quit when idle"),
            ("Ctrl+F", "search the transcript (n/N cycle, Esc clears)"),
            ("Ctrl+G", "copy the newest fenced code block (rebindable)"),
            ("Ctrl+T", "toggle the reasoning view (rebindable)"),
            (
                "@file",
                "type @ to complete project files; Tab/Enter accepts",
            ),
            (
                "Tab",
                "complete the highlighted slash command or @file mention",
            ),
            ("Ctrl+L", "refresh the screen"),
            (
                "Ctrl+Y / Ctrl+Shift+C",
                "copy latest reply or focused entry",
            ),
            (
                "Keybindings",
                "/settings → Keybindings or [settings.keybindings]",
            ),
            (
                "Drag transcript",
                "select one or more messages; Ctrl+Y copies them",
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
        ],
    ),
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
                "edit/write cards auto-expand; press d while focused or use /diff",
            ),
            (
                "Small layouts",
                "sidebar hides below 100 cols; header/footer compact; minimum 40×10",
            ),
        ],
    ),
];

fn help_lines() -> Vec<Line<'static>> {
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

pub(crate) fn help(f: &mut Frame, area: Rect, s: &TuiState) {
    let width = area.width.min(88);
    let lines = help_lines();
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
