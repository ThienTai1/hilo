use super::super::super::state::TuiState;
use crate::{theme, tui::widgets::diff_view};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

pub(crate) fn git(frame: &mut Frame, area: Rect, state: &TuiState) {
    let Some(modal) = &state.git_modal else {
        return;
    };
    let width = area.width.saturating_sub(8).min(116);
    let height = area.height.saturating_sub(4).min(34);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    let title = match &modal.status {
        Some(status) if status.dirty => format!(" Git · {} ", status.summary()),
        Some(_) => " Git · clean ".to_string(),
        None => " Git ".to_string(),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(title);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);
    let width = rows[0].width.max(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    match &modal.status {
        None => lines.push(Line::from(Span::styled(
            "Not a git repository (or git is unavailable).",
            Style::default().fg(theme::muted()),
        ))),
        Some(status) if !status.dirty => lines.push(Line::from(Span::styled(
            "Working tree clean.",
            Style::default().fg(theme::assistant()),
        ))),
        Some(status) => {
            if !modal.agent_files.is_empty() {
                lines.push(section("Agent-edited files this session"));
                for path in &modal.agent_files {
                    lines.push(Line::from(vec![
                        Span::styled("  * ", Style::default().fg(theme::accent())),
                        Span::styled(path.clone(), Style::default().fg(theme::body())),
                    ]));
                }
                lines.push(Line::from(""));
            }
            lines.push(section("Changed files"));
            for file in &status.files {
                let agent = modal.agent_files.iter().any(|path| {
                    let path = path.trim_start_matches("./");
                    path == file.path || file.path.ends_with(&format!("/{path}"))
                });
                let mut spans = vec![
                    Span::styled(
                        format!("  {}  ", file.status),
                        Style::default().fg(theme::warning()),
                    ),
                    Span::styled(file.path.clone(), Style::default().fg(theme::body())),
                    Span::styled(
                        format!("  ({})", file.label()),
                        Style::default().fg(theme::muted()),
                    ),
                ];
                if agent {
                    spans.push(Span::styled(
                        "  agent",
                        Style::default()
                            .fg(theme::accent())
                            .add_modifier(Modifier::BOLD),
                    ));
                }
                if let Some(original) = &file.original_path {
                    spans.push(Span::styled(
                        format!("  ← {original}"),
                        Style::default().fg(theme::muted()),
                    ));
                }
                lines.push(Line::from(spans));
            }
            if status.files.iter().all(|file| file.status == "??") {
                lines.push(Line::from(Span::styled(
                    "Only untracked files; there is no tracked diff to show.",
                    Style::default().fg(theme::muted()),
                )));
            }
        }
    }

    if !modal.diff.trim().is_empty() {
        lines.push(Line::from(""));
        lines.push(section("Diff (HEAD → working tree)"));
        lines.extend(diff_view::render(&modal.diff, width));
    } else if modal.status.as_ref().is_some_and(|status| status.dirty)
        && !modal
            .status
            .as_ref()
            .is_some_and(|status| status.files.iter().all(|file| file.status == "??"))
    {
        lines.push(Line::from(Span::styled(
            "No textual diff available.",
            Style::default().fg(theme::muted()),
        )));
    }

    let visible = rows[0].height as usize;
    let max_scroll = lines.len().saturating_sub(visible);
    let scroll = modal.scroll.min(max_scroll);
    let shown: Vec<Line<'static>> = lines
        .into_iter()
        .skip(scroll)
        .take(visible.max(1))
        .collect();
    frame.render_widget(Paragraph::new(shown).wrap(Wrap { trim: false }), rows[0]);
    frame.render_widget(
        Paragraph::new("↑/↓ scroll · Ctrl+Y copy · Esc close")
            .style(Style::default().fg(theme::muted())),
        rows[1],
    );
}

fn section(title: &str) -> Line<'static> {
    Line::from(Span::styled(
        title.to_string(),
        Style::default()
            .fg(theme::accent())
            .add_modifier(Modifier::BOLD),
    ))
}
