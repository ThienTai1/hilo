//! Pure search models: transcript find matching and query state.

use hilo_shared::composer::Composer;
use hilo_shared::widgets::truncate;

use crate::commands::SearchCommand;

/// One transcript entry flattened into searchable text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchEntry {
    pub index: usize,
    pub role: &'static str,
    pub text: String,
}

/// One match returned for the Find panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindMatch {
    pub index: usize,
    pub role: &'static str,
    pub text: String,
}

/// Find-in-transcript state independent of GPUI rendering.
#[derive(Debug, Default)]
pub struct FindState {
    pub input: Composer,
    /// Selected match index when cycling through results.
    pub selected: Option<usize>,
}

impl FindState {
    pub fn query(&self) -> &str {
        self.input.text()
    }

    pub fn clear(&mut self) {
        self.input.clear();
        self.selected = None;
    }

    pub fn apply(&mut self, command: SearchCommand, match_count: usize) {
        match command {
            SearchCommand::Clear => self.clear(),
            SearchCommand::Close => self.clear(),
            SearchCommand::Next => self.selected = cycle(self.selected, match_count, true),
            SearchCommand::Previous => self.selected = cycle(self.selected, match_count, false),
            SearchCommand::Edit => {}
        }
    }
}

fn cycle(selected: Option<usize>, count: usize, forward: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match (selected, forward) {
        (None, true) => 0,
        (None, false) => count - 1,
        (Some(index), true) => (index + 1) % count,
        (Some(index), false) => (index + count - 1) % count,
    })
}

/// Match transcript entries against a case-insensitive substring query.
pub fn find_matches(entries: &[SearchEntry], query: &str) -> Vec<FindMatch> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    entries
        .iter()
        .filter(|entry| entry.text.to_ascii_lowercase().contains(&needle))
        .map(|entry| FindMatch {
            index: entry.index,
            role: entry.role,
            text: truncate(&entry.text, 500),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_case_insensitively_and_truncates() {
        let entries = vec![
            SearchEntry {
                index: 0,
                role: "user",
                text: "Hello World".into(),
            },
            SearchEntry {
                index: 1,
                role: "assistant",
                text: "unrelated".into(),
            },
        ];
        let matches = find_matches(&entries, "  WORLD ");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].index, 0);
        assert!(find_matches(&entries, "   ").is_empty());
    }

    #[test]
    fn commands_cycle_through_matches() {
        let mut state = FindState::default();
        state.apply(SearchCommand::Next, 3);
        assert_eq!(state.selected, Some(0));
        state.apply(SearchCommand::Previous, 3);
        assert_eq!(state.selected, Some(2));
        state.apply(SearchCommand::Next, 3);
        assert_eq!(state.selected, Some(0));
        state.apply(SearchCommand::Clear, 0);
        assert_eq!(state.selected, None);
    }
}
