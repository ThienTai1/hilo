#![allow(unused_imports)]

use super::super::super::state::PendingApproval;
use crate::theme;
use crate::tui::widgets::diff_view;
use hilo_core::auth::AuthPrompt;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
pub(crate) fn approval(f: &mut Frame, a: Rect, p: &PendingApproval) {
    let w = a.width.min(100);
    let max_h = a.height.saturating_sub(2).max(1);
    let h = if p.info.ui_detail.is_some() {
        max_h.min(a.height.saturating_mul(3) / 4).max(12).min(max_h)
    } else {
        max_h.min(8)
    };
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
        .border_style(Style::default().fg(theme::warning()))
        .title(" Approval required ");
    let inner = b.inner(r);
    f.render_widget(b, r);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);

    let mut lines = vec![
        Line::from(Span::styled(
            format!("{}  ·  {}", p.info.tool_name, p.info.risk),
            Style::default()
                .fg(theme::warning())
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(p.info.summary.clone()),
        Line::from(""),
    ];
    if let Some(detail) = &p.info.ui_detail {
        lines.extend(diff_view::render(detail, chunks[0].width as usize));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[0]);
    f.render_widget(
        Paragraph::new(
            "[y] allow   [a] always allow (session)   [p] always allow (save)   [n] reject",
        )
        .alignment(Alignment::Center)
        .style(Style::default().fg(theme::muted())),
        chunks[1],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::channel::ApprovalInfo;
    use ratatui::{Terminal, backend::TestBackend};

    fn rendered_text(ui_detail: Option<&str>) -> String {
        let (respond, _rx) = tokio::sync::oneshot::channel();
        let pending = PendingApproval {
            info: ApprovalInfo {
                request_id: "approval_1".into(),
                tool_name: "edit".into(),
                risk: "RepositoryWrite".into(),
                summary: "call edit with {\"path\":\"a.rs\"}".into(),
                arguments: "{}".into(),
                ui_detail: ui_detail.map(str::to_string),
                working_dir: "/repo".into(),
            },
            respond,
        };
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| approval(frame, frame.area(), &pending))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..24 {
            for x in 0..80 {
                text.push_str(buffer.cell((x, y)).unwrap().symbol());
            }
            text.push('\n');
        }
        text
    }

    #[test]
    fn approval_modal_shows_a_diff_preview_and_keeps_the_footer() {
        let text = rendered_text(Some("--- a/a.rs\n+++ b/a.rs\n-old\n+new"));
        assert!(text.contains("-old"), "{text}");
        assert!(text.contains("+new"), "{text}");
        assert!(text.contains("[y] allow"), "{text}");
        assert!(text.contains("[n] reject"), "{text}");
    }

    #[test]
    fn approval_modal_without_a_diff_still_renders_the_actions() {
        let text = rendered_text(None);
        assert!(text.contains("call edit"), "{text}");
        assert!(text.contains("[y] allow"), "{text}");
    }
}
