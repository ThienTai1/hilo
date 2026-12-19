#![allow(unused_imports)]

use super::super::super::state::PendingApproval;
use crate::theme;
use hilo_core::auth::AuthPrompt;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
pub(crate) fn approval(f: &mut Frame, a: Rect, p: &PendingApproval) {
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
        .border_style(Style::default().fg(theme::warning()))
        .title(" Approval required ");
    let inner = b.inner(r);
    f.render_widget(b, r);
    let text = format!(
        "{}  ·  {}\n{}\n\n[y] allow   [a] always allow   [n] reject",
        p.info.tool_name, p.info.risk, p.info.summary
    );
    f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inner)
}
