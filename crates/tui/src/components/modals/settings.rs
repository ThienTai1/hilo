use super::super::super::state::{SettingKind, TuiState};
use crate::theme;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

pub(crate) fn settings(f: &mut Frame, area: Rect, s: &TuiState) {
    let width = area.width.min(74);
    let height = area.height.saturating_sub(2).min(20);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(" Settings  ·  Enter toggle/edit  ·  s save  ·  Esc cancel ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let rows = s.settings.rows();
    let mut lines = Vec::new();
    let mut selected_line = 0;
    let mut last_section: Option<&str> = None;
    for (i, row) in rows.iter().enumerate() {
        if last_section != Some(row.section) {
            if last_section.is_some() {
                lines.push(Line::from(""));
            }
            lines.push(Line::from(Span::styled(
                row.section.to_string(),
                Style::default()
                    .fg(theme::accent())
                    .add_modifier(Modifier::BOLD),
            )));
            last_section = Some(row.section);
        }
        let selected = i == s.settings.selected;
        if selected {
            selected_line = lines.len();
        }
        let value = if selected {
            s.settings.editing.as_deref().unwrap_or(row.value.as_str())
        } else {
            row.value.as_str()
        };
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(theme::accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::body())
        };
        let kind_hint = match row.kind {
            SettingKind::Number => "✎",
            SettingKind::Choice => "‹ ›",
            SettingKind::Bool => " ",
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{} {:<31}", if selected { "›" } else { " " }, row.label),
                style,
            ),
            Span::styled(
                format!("{value:>8} {kind_hint}"),
                if selected {
                    style
                } else {
                    Style::default().fg(theme::warning())
                },
            ),
        ]));
    }
    if let Some(status) = &s.settings.status {
        lines.push(Line::from(Span::styled(
            status.clone(),
            Style::default().fg(theme::error()),
        )));
    }

    let visible = inner.height as usize;
    let scroll = selected_line.saturating_sub(visible.saturating_sub(1));
    let shown = lines
        .into_iter()
        .skip(scroll)
        .take(visible.max(1))
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(shown).wrap(Wrap { trim: false }), inner);
}
