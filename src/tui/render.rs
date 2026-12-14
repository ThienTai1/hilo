use super::markdown;
use super::state::{PendingApproval, Speaker, TuiState};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap,
    },
};
const SPINNER: [&str; 4] = ["·", "⠋", "⠙", "⠸"];
pub fn draw(f: &mut Frame, s: &TuiState) {
    let a = f.area();
    let input = composer_height(s, a.width);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(4),
            Constraint::Length(input),
            Constraint::Length(2),
        ])
        .split(a);
    header(f, chunks[0], s);
    transcript(f, chunks[1], s);
    composer(f, chunks[2], s);
    footer(f, chunks[3], s);
    if let Some(p) = &s.pending {
        approval(f, a, p);
    } else if s.model_picker_open {
        model_picker(f, a, s);
    } else if s.settings.open {
        settings(f, a, s);
    } else if s.palette_visible() {
        palette(f, chunks[2], s);
    }
}
fn header(f: &mut Frame, a: Rect, s: &TuiState) {
    let path = if let Some(branch) = &s.project_branch {
        format!("{}  ({branch})", s.project)
    } else {
        s.project.clone()
    };
    let line = Line::from(vec![
        Span::styled(
            " HILO ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            path,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    f.render_widget(Paragraph::new(line), a)
}
fn transcript(f: &mut Frame, a: Rect, s: &TuiState) {
    let inner = Rect {
        width: a.width.saturating_sub(1),
        ..a
    };
    let mut lines = Vec::new();
    for (i, e) in s.entries.iter().enumerate() {
        if i > 0 {
            lines.push(Line::from(""));
        }
        entry(&mut lines, e, s.tick);
    }
    if s.show_reasoning && !s.reasoning.is_empty() {
        entry(
            &mut lines,
            &super::state::TranscriptEntry {
                speaker: Speaker::Reasoning,
                text: s.reasoning.clone(),
                tool_running: false,
                tool_error: false,
                expanded: false,
                ui_detail: None,
                tool_call_id: None,
            },
            s.tick,
        );
    }
    if !s.streaming.is_empty() {
        entry(
            &mut lines,
            &super::state::TranscriptEntry {
                speaker: Speaker::Assistant,
                text: s.streaming.clone(),
                tool_running: false,
                tool_error: false,
                expanded: false,
                ui_detail: None,
                tool_call_id: None,
            },
            s.tick,
        );
    }
    if lines.is_empty() {
        lines.extend([
            Line::from(""),
            Line::from(Span::styled(
                " Ask about this project, make a change, or run a check.",
                Style::default().fg(Color::Gray),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "[Context]",
                Style::default().fg(Color::Yellow),
            )),
        ]);
        if s.context_files.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No project instruction files loaded",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            lines.extend(s.context_files.iter().map(|file| {
                Line::from(Span::styled(
                    format!("  {file}"),
                    Style::default().fg(Color::DarkGray),
                ))
            }));
        }
    }
    let p = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = p.line_count(inner.width);
    let max = total.saturating_sub(inner.height as usize);
    let scroll = max
        .saturating_sub(s.scroll_from_bottom)
        .min(u16::MAX as usize) as u16;
    f.render_widget(p.scroll((scroll, 0)), inner);
    let mut scrollbar = ScrollbarState::new(total).position(scroll as usize);
    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .thumb_style(Style::default().fg(Color::Cyan))
            .track_style(Style::default().fg(Color::DarkGray))
            .begin_symbol(None)
            .end_symbol(None),
        a,
        &mut scrollbar,
    );
}
fn entry(lines: &mut Vec<Line<'static>>, e: &super::state::TranscriptEntry, tick: usize) {
    let (label, color) = match e.speaker {
        Speaker::User => ("", Color::Cyan),
        Speaker::Assistant => ("", Color::Green),
        Speaker::Reasoning => ("", Color::DarkGray),
        Speaker::Tool => (
            "tool",
            if e.tool_error {
                Color::Red
            } else {
                Color::Yellow
            },
        ),
        Speaker::System => ("info", Color::DarkGray),
        Speaker::Error => ("error", Color::Red),
    };
    if matches!(e.speaker, Speaker::Tool | Speaker::Reasoning) {
        let (summary, detail) = e.text.split_once('\n').unwrap_or((&e.text, ""));
        let marker = if e.expanded { "▾" } else { "▸" };
        let color = if e.tool_error {
            Color::Red
        } else {
            Color::DarkGray
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker} "), Style::default().fg(color)),
            Span::styled(
                summary.to_string(),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if e.tool_running {
                    format!(" {}", SPINNER[tick % 4])
                } else {
                    String::new()
                },
                Style::default().fg(Color::Yellow),
            ),
        ]));
        if e.expanded && (!detail.is_empty() || e.ui_detail.is_some()) {
            let detail = e.ui_detail.as_deref().unwrap_or(detail);
            lines.extend(detail.lines().map(|line| {
                let line_color = if line.starts_with('+') && !line.starts_with("+++") {
                    Color::Green
                } else if line.starts_with('-') && !line.starts_with("---") {
                    Color::Red
                } else if line.starts_with("@@") {
                    Color::Cyan
                } else {
                    Color::Gray
                };
                Line::from(Span::styled(
                    format!("    {line}"),
                    Style::default().fg(line_color),
                ))
            }));
        }
        return;
    }
    for (i, text) in e.text.lines().enumerate() {
        let mut spans = vec![
            Span::styled(
                if i == 0 {
                    format!("  {label:<5} ")
                } else {
                    "         ".into()
                },
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                text.to_string(),
                Style::default().fg(if e.speaker == Speaker::Assistant {
                    Color::Gray
                } else {
                    Color::White
                }),
            ),
        ];
        if i == 0 && e.tool_running {
            spans.push(Span::styled(
                format!(" {}", SPINNER[tick % 4]),
                Style::default().fg(Color::Yellow),
            ))
        }
        if e.speaker == Speaker::Assistant {
            lines.extend(markdown::render(text, Style::default().fg(Color::Gray)));
        } else if e.speaker == Speaker::User {
            lines.push(Line::from(vec![Span::styled(
                format!(" {text} "),
                Style::default().fg(Color::White).bg(Color::Rgb(45, 55, 64)),
            )]));
        } else {
            if e.speaker == Speaker::Tool {
                let background = if e.tool_error {
                    Color::Rgb(75, 38, 38)
                } else {
                    Color::Rgb(38, 65, 45)
                };
                for span in &mut spans {
                    span.style = span.style.bg(background);
                }
            }
            lines.push(Line::from(spans));
        }
    }
}
fn composer(f: &mut Frame, a: Rect, s: &TuiState) {
    let color = if s.running {
        Color::Yellow
    } else {
        Color::Cyan
    };
    let b = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(color));
    let inner = b.inner(a);
    f.render_widget(b, a);
    let text = if s.input.is_empty() {
        "›  Ask Hilo…".into()
    } else {
        format!("›  {}", s.input)
    };
    f.render_widget(
        Paragraph::new(text)
            .style(Style::default().fg(if s.running {
                Color::DarkGray
            } else {
                Color::White
            }))
            .wrap(Wrap { trim: false }),
        inner,
    );
    if !s.running && inner.width > 0 && inner.height > 0 {
        let (row, column) = cursor_position(&s.input, s.cursor, inner.width as usize);
        let scroll = row.saturating_sub(inner.height as usize - 1);
        let y = inner.y.saturating_add(row.saturating_sub(scroll) as u16);
        let x = inner
            .x
            .saturating_add(column.min(inner.width as usize - 1) as u16);
        f.set_cursor_position((x, y));
    }
}

fn cursor_position(input: &str, cursor: usize, width: usize) -> (usize, usize) {
    let width = width.max(1);
    let mut row = 0;
    let mut column = 3.min(width.saturating_sub(1)); // composer prompt: "›  "
    for (index, character) in input.chars().take(cursor).enumerate() {
        let _ = index;
        if character == '\n' {
            row += 1;
            column = 0;
        } else {
            if column >= width {
                row += 1;
                column = 0;
            }
            column += 1;
            if column >= width {
                row += 1;
                column = 0;
            }
        }
    }
    (row, column.min(width - 1))
}

fn composer_height(s: &TuiState, width: u16) -> u16 {
    let content_width = width.saturating_sub(1).max(1) as usize;
    let (row, column) = cursor_position(&s.input, s.input.chars().count(), content_width);
    let mut visual_rows = row + 1;
    let total_width = s.input.chars().count() + 3;
    if s.input.is_empty() {
        visual_rows = 1;
    } else if total_width > content_width {
        visual_rows = visual_rows.max(total_width.div_ceil(content_width));
    }
    let _ = column;
    (visual_rows.clamp(1, 6) as u16) + 2
}
fn footer(f: &mut Frame, a: Rect, s: &TuiState) {
    let hint = if s.model_picker_open {
        "↑/↓ move  ·  Enter select  ·  Esc close"
    } else if s.pending.is_some() {
        "y allow  a always  n reject"
    } else if s.running {
        "Esc/Ctrl-C interrupt  ·  PgUp/PgDn or mouse wheel scroll"
    } else {
        "Enter send  ·  Shift+Enter newline  ·  / commands  ·  Ctrl-C quit"
    };
    let project = if let Some(branch) = &s.project_branch {
        format!("{}/{}", s.project, branch)
    } else {
        s.project.clone()
    };
    f.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(format!(" {}", hint), Style::default().fg(Color::DarkGray)),
                Span::raw("  "),
                Span::styled(&s.status, Style::default().fg(Color::Gray)),
            ]),
            Line::from(vec![
                Span::styled(format!(" {project}"), Style::default().fg(Color::DarkGray)),
                Span::raw("  ·  "),
                Span::styled(
                    format!("{} / {}", s.endpoint, s.model),
                    Style::default().fg(Color::Cyan),
                ),
            ]),
        ]),
        a,
    )
}

fn model_picker(f: &mut Frame, area: Rect, s: &TuiState) {
    let width = area.width.min(76);
    let row_count = s.installed_models.len().max(1);
    let height = (row_count as u16 + 4).min(area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" Installed Ollama models ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    if s.models_loading {
        f.render_widget(Paragraph::new("Checking installed models…"), inner);
        return;
    }
    if let Some(error) = &s.models_error {
        f.render_widget(
            Paragraph::new(format!("Could not load models: {error}")).wrap(Wrap { trim: false }),
            inner,
        );
        return;
    }
    if s.installed_models.is_empty() {
        f.render_widget(
            Paragraph::new("No models installed in this Ollama instance."),
            inner,
        );
        return;
    }

    let rows = s
        .installed_models
        .iter()
        .enumerate()
        .map(|(index, model)| {
            let selected = index == s.model_picker_selected;
            let active = model == &s.model;
            let style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            Line::from(vec![
                Span::styled(
                    format!("{} {}", if selected { "›" } else { " " }, model),
                    style,
                ),
                Span::styled(
                    format!("  ollama · {model}"),
                    if selected {
                        style
                    } else {
                        Style::default().fg(Color::DarkGray)
                    },
                ),
                Span::styled(
                    if active { "  (current)" } else { "" },
                    Style::default().fg(Color::Green),
                ),
            ])
        })
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(rows), inner);
}

fn palette(f: &mut Frame, input: Rect, s: &TuiState) {
    let suggestions = s.suggestions();
    if suggestions.is_empty() {
        return;
    }
    let height = (suggestions.len() as u16 + 2).min(9);
    let area = Rect {
        x: input.x,
        y: input.y.saturating_sub(height),
        width: input.width.min(64),
        height,
    };
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" Commands ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let lines = suggestions
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let selected = i == s.palette_selected;
            let style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            Line::from(vec![
                Span::styled(
                    format!("{} {:<14}", if selected { "›" } else { " " }, item.label),
                    style,
                ),
                Span::styled(
                    item.detail.clone(),
                    if selected {
                        style
                    } else {
                        Style::default().fg(Color::DarkGray)
                    },
                ),
            ])
        })
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(lines), inner);
}

fn settings(f: &mut Frame, area: Rect, s: &TuiState) {
    let width = area.width.min(72);
    let height = area.height.min(14);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" Settings  ·  Esc close  ·  Ctrl+S save ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);
    let rows = s.settings.rows();
    let mut lines = Vec::new();
    for (i, (label, value)) in rows.iter().enumerate() {
        let selected = i == s.settings.selected;
        let value = if selected {
            s.settings.editing.as_deref().unwrap_or(value)
        } else {
            value
        };
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{} {:<29}", if selected { "›" } else { " " }, label),
                style,
            ),
            Span::styled(
                format!("{value:>8}"),
                if selected {
                    style
                } else {
                    Style::default().fg(Color::Yellow)
                },
            ),
        ]));
    }
    if let Some(status) = &s.settings.status {
        lines.push(Line::from(Span::styled(
            status.clone(),
            Style::default().fg(Color::Red),
        )));
    }
    f.render_widget(Paragraph::new(lines), inner);
}
fn approval(f: &mut Frame, a: Rect, p: &PendingApproval) {
    let w = a.width.min(78);
    let h = 8.min(a.height.saturating_sub(2));
    let x = a.x + (a.width - w) / 2;
    let y = a.y + (a.height - h) / 2;
    let r = Rect {
        x,
        y,
        width: w,
        height: h,
    };
    f.render_widget(Clear, r);
    let b = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow))
        .title(" Approval required ");
    let inner = b.inner(r);
    f.render_widget(b, r);
    let text = format!(
        "{}  ·  {}\n{}\n\n[y] allow   [a] always allow   [n] reject",
        p.info.tool_name, p.info.risk, p.info.summary
    );
    f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inner)
}
