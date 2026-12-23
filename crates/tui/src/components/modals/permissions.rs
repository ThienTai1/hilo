use super::super::super::state::{PermissionsModal, TuiState, risk_label};
use crate::theme;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

const POLICY_DESCRIPTIONS: [&str; 4] = [
    "read tools run without asking",
    "edit/write tools run without asking",
    "bash skips approval by default",
    "destructive bash skips approval",
];

pub(crate) fn permissions(f: &mut Frame, area: Rect, state: &TuiState) {
    let Some(modal) = state.permissions_modal.as_ref() else {
        return;
    };
    let width = area.width.min(88);
    let grant_lines = modal.grants.len().max(1) as u16;
    let rule_lines = modal.rules.len().max(1) as u16;
    let status_lines = u16::from(modal.status.is_some());
    let desired_height = 14 + grant_lines + rule_lines + status_lines;
    let height = area.height.saturating_sub(4).max(1).min(desired_height);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::accent()))
        .title(" Permissions · Enter toggle/revoke · x revoke · c clear session · C clear saved · Esc close ");
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let mut lines = Vec::new();
    let mut selected_line = 0;
    let header_style = Style::default()
        .fg(theme::accent())
        .add_modifier(Modifier::BOLD);

    lines.push(Line::from(Span::styled(
        " Policy (saved to config · applies to future turns)",
        header_style,
    )));
    for (index, description) in POLICY_DESCRIPTIONS.iter().enumerate() {
        let selected = state
            .permissions_modal
            .as_ref()
            .is_some_and(|modal| modal.selected == index);
        if selected {
            selected_line = lines.len();
        }
        let enabled = modal.policy_value(&state.settings.values, index);
        let label = PermissionsModal::POLICY_LABELS[index];
        let row_style = if selected {
            Style::default()
                .fg(theme::on_accent())
                .bg(theme::accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::body())
        };
        let box_style = if selected {
            row_style
        } else if enabled {
            Style::default().fg(theme::accent())
        } else {
            Style::default().fg(theme::muted())
        };
        let desc_style = if selected {
            row_style
        } else {
            Style::default().fg(theme::muted())
        };
        lines.push(Line::from(vec![
            Span::styled(if selected { " › " } else { "   " }, row_style),
            Span::styled(if enabled { "[x] " } else { "[ ] " }, box_style),
            Span::styled(format!("{label:<32}"), row_style),
            Span::styled(*description, desc_style),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " Session grants (Always Allow · this session only)",
        header_style,
    )));
    if modal.grants.is_empty() {
        lines.push(Line::from(Span::styled(
            "   No session grants yet. Press a on an approval prompt to add one.",
            Style::default().fg(theme::muted()),
        )));
    } else {
        for (grant_index, (tool, risk)) in modal.grants.iter().enumerate() {
            let index = PermissionsModal::POLICY_ROWS + grant_index;
            let selected = modal.selected == index;
            if selected {
                selected_line = lines.len();
            }
            let row_style = if selected {
                Style::default()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::body())
            };
            let detail_style = if selected {
                row_style
            } else {
                Style::default().fg(theme::muted())
            };
            lines.push(Line::from(vec![
                Span::styled(if selected { " › " } else { "   " }, row_style),
                Span::styled(format!("{tool:<24}"), row_style),
                Span::styled(format!(" · {}", risk_label(*risk)), detail_style),
            ]));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " Persistent rules (saved to config · survive restarts)",
        header_style,
    )));
    if modal.rules.is_empty() {
        lines.push(Line::from(Span::styled(
            "   No persistent rules yet. Press p on an approval prompt to save one.",
            Style::default().fg(theme::muted()),
        )));
    } else {
        for (rule_index, (tool, risk)) in modal.rules.iter().enumerate() {
            let index = PermissionsModal::POLICY_ROWS + modal.grants.len() + rule_index;
            let selected = modal.selected == index;
            if selected {
                selected_line = lines.len();
            }
            let row_style = if selected {
                Style::default()
                    .fg(theme::on_accent())
                    .bg(theme::accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::body())
            };
            let detail_style = if selected {
                row_style
            } else {
                Style::default().fg(theme::muted())
            };
            lines.push(Line::from(vec![
                Span::styled(if selected { " › " } else { "   " }, row_style),
                Span::styled(format!("{tool:<24}"), row_style),
                Span::styled(format!(" · {}", risk_label(*risk)), detail_style),
            ]));
        }
    }

    if let Some(status) = &modal.status {
        let style = if status.contains("failed") || status.contains("error") {
            Style::default().fg(theme::error())
        } else {
            Style::default().fg(theme::warning())
        };
        lines.push(Line::from(Span::styled(format!(" {status}"), style)));
    }

    let visible = inner.height as usize;
    let scroll = selected_line.saturating_sub(visible.saturating_sub(1));
    let shown = lines
        .into_iter()
        .skip(scroll)
        .take(visible.max(1))
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(shown), inner);
}
