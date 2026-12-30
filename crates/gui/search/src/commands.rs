//! Commands understood by the Find panel.

/// Actions available while the Find panel is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchCommand {
    /// Keep editing the query (typing, backspace, cursor movement).
    Edit,
    /// Select the next match.
    Next,
    /// Select the previous match.
    Previous,
    /// Clear the current query.
    Clear,
    /// Dismiss the search UI.
    Close,
}

impl SearchCommand {
    /// Map a normalized key name (with command modifier flag) to a search
    /// command. Returns `None` for plain text input, which is `Edit`.
    pub fn from_key(key: &str, command_mod: bool, shift: bool) -> Option<Self> {
        if command_mod && key == "g" {
            return Some(if shift {
                SearchCommand::Previous
            } else {
                SearchCommand::Next
            });
        }
        match key {
            "escape" => Some(SearchCommand::Close),
            "enter" if shift => Some(SearchCommand::Previous),
            "enter" => Some(SearchCommand::Next),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_search_navigation_keys() {
        assert_eq!(
            SearchCommand::from_key("g", true, false),
            Some(SearchCommand::Next)
        );
        assert_eq!(
            SearchCommand::from_key("g", true, true),
            Some(SearchCommand::Previous)
        );
        assert_eq!(
            SearchCommand::from_key("escape", false, false),
            Some(SearchCommand::Close)
        );
        assert_eq!(SearchCommand::from_key("a", false, false), None);
    }
}
