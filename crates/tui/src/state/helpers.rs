//! View-model helper functions shared by state modules.

use super::*;

pub(super) fn fork_preview(text: &str) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars = compact.chars().count();
    if chars > 72 {
        let truncated: String = compact.chars().take(72).collect();
        format!("{truncated}…")
    } else {
        compact
    }
}

pub(super) fn bash_command_from_args(name: &str, args: &str) -> Option<String> {
    if name != "bash" {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(args)
        .ok()?
        .get("command")?
        .as_str()
        .map(str::to_owned)
}

/// Build the typed result payload for a finished tool card. `edit`/`write`
/// carry a diff; every other tool carries its textual output.
pub(super) fn tool_payload_for(
    name: &str,
    ui_detail: Option<String>,
    output: &str,
) -> Option<ToolPayload> {
    if let Some(detail) = ui_detail {
        let path = detail
            .lines()
            .find_map(|line| line.strip_prefix("+++ b/"))
            .map(|path| path.trim().to_string())
            .filter(|path| !path.is_empty());
        return Some(ToolPayload::Diff { path, body: detail });
    }
    if matches!(name, "edit" | "write") {
        return None;
    }
    Some(ToolPayload::Text {
        detail: output.to_string(),
    })
}

pub(super) fn preview(t: &str) -> String {
    t.lines()
        .take(2)
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(180)
        .collect()
}

/// Format a compaction divider label using the summarization request's token
/// usage, e.g. `Compaction - 100K in - 1K out`.
pub(super) fn compaction_label(outcome: &CompactionOutcome) -> String {
    format!(
        "Compaction - {} in - {} out",
        compact_token_count(outcome.usage.input_tokens),
        compact_token_count(outcome.usage.output_tokens)
    )
}

pub(super) fn compact_token_count(tokens: Option<u64>) -> String {
    let Some(tokens) = tokens else {
        return "?".into();
    };
    if tokens < 1_000 {
        tokens.to_string()
    } else if tokens < 1_000_000 {
        format!("{}K", trim_compact_decimal(tokens as f64 / 1_000.0))
    } else {
        format!("{}M", trim_compact_decimal(tokens as f64 / 1_000_000.0))
    }
}

pub(super) fn trim_compact_decimal(value: f64) -> String {
    let formatted = format!("{value:.1}");
    formatted
        .strip_suffix(".0")
        .map(str::to_string)
        .unwrap_or(formatted)
}
