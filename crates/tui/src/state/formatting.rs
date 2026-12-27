//! Compact formatting helpers for tokens, durations, usage, and costs.

use super::*;

/// Compact input/output token summary for status lines, or `None` when the
/// provider has not reported any usage.
pub(crate) fn token_summary(usage: &TokenUsage) -> Option<String> {
    match (usage.input_tokens, usage.output_tokens) {
        (None, None) => None,
        (input, output) => {
            let mut parts = Vec::new();
            if let Some(input) = input {
                parts.push(format!("↑{}", format_tokens(input)));
            }
            if let Some(output) = output {
                parts.push(format!("↓{}", format_tokens(output)));
            }
            Some(parts.join(" "))
        }
    }
}

/// Format a token count for compact display (`999`, `12.3k`, `1.2m`).
pub(crate) fn format_tokens(tokens: u64) -> String {
    fn trim_decimal(value: f64) -> String {
        let formatted = format!("{value:.1}");
        formatted
            .strip_suffix(".0")
            .map(str::to_string)
            .unwrap_or(formatted)
    }
    if tokens < 1_000 {
        tokens.to_string()
    } else if tokens < 1_000_000 {
        format!("{}k", trim_decimal(tokens as f64 / 1_000.0))
    } else {
        format!("{}m", trim_decimal(tokens as f64 / 1_000_000.0))
    }
}

/// Compact wall-clock label for turn runtimes.
pub(crate) fn format_duration(duration: Duration) -> String {
    if duration.as_secs_f64() < 1.0 {
        return format!("{}ms", duration.as_millis());
    }
    let secs = duration.as_secs_f64();
    if secs < 60.0 {
        format!("{secs:.1}s")
    } else {
        let minutes = duration.as_secs() / 60;
        let seconds = duration.as_secs() % 60;
        format!("{minutes}m {seconds:02}s")
    }
}

/// Extract fenced code block bodies from Markdown text, in order. An unclosed
/// fence (for example during streaming) still yields the collected lines.
pub(crate) fn extract_fenced_code_blocks(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut in_code = false;
    for line in text.split('\n') {
        if line.trim_start().starts_with("```") {
            if in_code {
                blocks.push(current.join("\n"));
                current.clear();
                in_code = false;
            } else {
                in_code = true;
            }
            continue;
        }
        if in_code {
            current.push(line);
        }
    }
    if in_code && !current.is_empty() {
        blocks.push(current.join("\n"));
    }
    blocks
}

pub(super) fn format_estimated_cost(cost: f64) -> String {
    if !cost.is_finite() || cost <= 0.0 {
        "~$0.00".into()
    } else if cost < 0.0001 {
        format!("~${cost:.6}")
    } else if cost < 0.01 {
        format!("~${cost:.4}")
    } else if cost < 1.0 {
        format!("~${cost:.3}")
    } else {
        format!("~${cost:.2}")
    }
}
