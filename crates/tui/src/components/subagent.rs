//! Transcript card for a foreground `/subagent` run.
//!
//! The card is a normal transcript block (it scrolls with the conversation
//! instead of covering the bottom of the viewport). A dot-scale animation in
//! the header signals that the child turn is still running:
//!
//! ```text
//!  ● subagent  "Find how GpuiBorrow prevents double-borrow"
//!    elapsed: 4.2s · 3 tools · @ollama/qwen2.5:latest
//! ```

use super::super::state::SubagentProgressState;
use crate::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use std::time::Duration;

/// A single dot that grows and shrinks to signal the run is still active.
const DOT_SIZES: [&str; 3] = ["·", "•", "●"];
const WAVE: [usize; 6] = [0, 1, 2, 1, 0, 0];

fn dot_scale(tick: usize) -> &'static str {
    DOT_SIZES[WAVE[tick % WAVE.len()]]
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    if max == 0 {
        return String::new();
    }
    if max == 1 {
        return "…".to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

fn short_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis < 1000 {
        format!("{millis}ms")
    } else {
        format!("{:.1}s", duration.as_secs_f64())
    }
}

/// Build the two-line card rendered as a transcript block.
pub(crate) fn card_lines(
    state: &SubagentProgressState,
    tick: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let dots = dot_scale(tick);

    // Header: `● subagent  "prompt"`. The role badge is intentionally hidden
    // for this version.
    let fixed = dots.chars().count() + 1 + "subagent".chars().count() + 2 + 2;
    let prompt_budget = width.saturating_sub(fixed).max(4);
    let header = Line::from(vec![
        Span::styled(
            format!("{dots} "),
            Style::default()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "subagent".to_string(),
            Style::default()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  \"{}\"", truncate(&state.prompt, prompt_budget)),
            Style::default().fg(theme::body()),
        ),
    ]);

    // Footer: `  elapsed: 4.2s · 3 tools · @target`
    let mut meta = format!(
        "  elapsed: {} · {} tools",
        short_duration(state.started.elapsed()),
        state.tools
    );
    if state.errors > 0 {
        meta.push_str(&format!(" · {} error(s)", state.errors));
    }
    if let Some(target) = state
        .target
        .as_deref()
        .filter(|target| !target.trim().is_empty())
    {
        meta.push_str(&format!(" · @{}", target.trim()));
    }
    let footer = Line::from(vec![Span::styled(
        truncate(&meta, width),
        Style::default().fg(theme::muted()),
    )]);

    vec![header, footer]
}

/// Plain-text rendering of the card, used by tests and lightweight previews.
#[cfg(test)]
fn plain(lines: &[Line<'_>]) -> String {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    pub(super) fn state() -> SubagentProgressState {
        SubagentProgressState {
            prompt: "Find how GpuiBorrow prevents double-borrow".into(),
            role: "explore",
            target: Some("ollama/qwen2.5:latest".into()),
            tools: 3,
            errors: 0,
            started: Instant::now(),
        }
    }

    #[test]
    fn card_renders_header_and_meta_without_step_trail() {
        let text = plain(&card_lines(&state(), 0, 100));
        assert!(text.contains("subagent"), "{text}");
        assert!(!text.contains('['), "role badge should be hidden: {text}");
        assert!(
            text.contains("Find how GpuiBorrow prevents double-borrow"),
            "{text}"
        );
        assert!(text.contains("3 tools"), "{text}");
        assert!(text.contains("elapsed:"), "{text}");
        assert!(text.contains("@ollama/qwen2.5:latest"), "{text}");
        assert!(!text.contains("summarize"), "{text}");
        assert!(!text.contains('→'), "{text}");
    }

    #[test]
    fn dot_scale_animation_changes_frames() {
        let frames: Vec<&str> = (0..WAVE.len()).map(dot_scale).collect();
        assert!(frames.iter().all(|frame| frame.chars().count() == 1));
        assert!(
            frames.windows(2).any(|pair| pair[0] != pair[1]),
            "dot scale should animate: {frames:?}"
        );
        assert!(frames.contains(&"●"), "{frames:?}");
    }

    #[test]
    fn narrow_card_truncates_without_overflowing_width() {
        let lines = card_lines(&state(), 0, 42);
        let text = plain(&lines);
        for line in text.lines() {
            assert!(
                line.chars().count() <= 42,
                "{line:?} exceeds width: {}",
                line.chars().count()
            );
        }
        assert!(text.contains('…'), "{text}");
    }
}

#[cfg(test)]
mod state_tests {
    use crate::tui::state::TuiState;
    use hilo_core::session::{Session, SessionMeta};
    use hilo_core::tools::types::SubagentActivity;
    use std::path::PathBuf;

    #[test]
    fn activity_updates_card_counts_and_finish_clears_it() {
        let mut state = TuiState::from_session(&Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "ollama",
            "qwen2.5",
        )));
        state.subagent = Some(super::tests::state());
        state.subagent.as_mut().unwrap().tools = 0;
        state.subagent_activity(SubagentActivity::Step("plan".into()));
        state.subagent_activity(SubagentActivity::ToolFinished {
            name: "read".into(),
            ok: true,
        });
        state.subagent_activity(SubagentActivity::ToolFinished {
            name: "bash".into(),
            ok: false,
        });
        let progress = state.subagent.as_ref().unwrap();
        assert_eq!(progress.tools, 2);
        assert_eq!(progress.errors, 1);

        state.finish(Ok(hilo_core::agent::TurnOutcome::default()));
        assert!(state.subagent.is_none());
    }
}
