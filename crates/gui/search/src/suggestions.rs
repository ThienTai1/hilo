//! Composer suggestion catalog: slash commands and `@file` mentions.
//!
//! Pure logic so completion behavior can be unit-tested without a GPUI window.

/// One command catalog row supplied by the workspace command parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSuggestionSpec {
    pub usage: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    Command,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    /// Primary label shown in the popup.
    pub label: String,
    /// Secondary hint (command description or file category).
    pub detail: String,
    /// Replacement for the active token before the cursor.
    pub completion: String,
    /// Number of characters immediately before the cursor replaced by
    /// `completion`.
    pub replace_chars: usize,
}

/// Suggestions for the composer text at byte offset `cursor`.
pub fn suggestions(
    text: &str,
    cursor: usize,
    project_files: &[String],
    commands: &[CommandSuggestionSpec],
) -> Vec<Suggestion> {
    let cursor = cursor.min(text.len());
    let before = &text[..cursor];
    let after = &text[cursor..];

    if let Some(file_token) = mention_token(before) {
        let query = file_token.trim_start_matches('@').to_lowercase();
        let leading_quote = query.starts_with('"');
        let query = query.trim_start_matches('"');
        let mut matches: Vec<(usize, &String)> = project_files
            .iter()
            .filter_map(|path| {
                let lower = path.to_lowercase();
                let score = if query.is_empty() {
                    Some(0)
                } else if lower.starts_with(query) {
                    Some(1)
                } else if lower
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| name.starts_with(query))
                {
                    Some(2)
                } else if lower.contains(query) {
                    Some(3)
                } else {
                    None
                }?;
                Some((score, path))
            })
            .collect();
        matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        let _ = leading_quote;
        let replace_chars = file_token.chars().count();
        return matches
            .into_iter()
            .take(8)
            .map(|(_, path)| {
                let formatted = if path.chars().any(char::is_whitespace) {
                    format!("@\"{path}\" ")
                } else {
                    format!("@{path} ")
                };
                // Preserve text after the cursor by replacing only the token
                // before it; a trailing space separates the mention from it.
                let _ = after;
                Suggestion {
                    kind: SuggestionKind::File,
                    label: path.clone(),
                    detail: "file".into(),
                    completion: formatted,
                    replace_chars,
                }
            })
            .collect();
    }

    let trimmed = before.trim_start();
    if trimmed.starts_with('/')
        && !trimmed.contains('\n')
        && !trimmed.chars().any(char::is_whitespace)
        && before == trimmed
    {
        let replace_chars = trimmed.chars().count();
        let prefix = trimmed.to_ascii_lowercase();
        return commands
            .iter()
            .filter(|spec| {
                let name = spec.usage.split_whitespace().next().unwrap_or("");
                name.starts_with(&prefix)
            })
            .map(|spec| Suggestion {
                kind: SuggestionKind::Command,
                label: spec.usage.to_string(),
                detail: spec.description.to_string(),
                completion: command_completion(spec.usage),
                replace_chars,
            })
            .collect();
    }

    Vec::new()
}

/// Return the active `@token` at the end of `before` when it starts at a word
/// boundary (start of input or after whitespace), which excludes email-like
/// tokens such as `user@example.com`.
fn mention_token(before: &str) -> Option<&str> {
    let trimmed = before.trim_end_matches('"');
    if before.ends_with('"') && before.matches('"').count() % 2 == 1 {
        // inside a quoted mention: search from the opening quote
        let start = before.rfind('"')?;
        let token = &before[start..];
        if token.starts_with('"') {
            return None;
        }
    }
    let index = trimmed.rfind('@')?;
    let prefix = &trimmed[..index];
    if !prefix.is_empty() && !prefix.chars().last().is_some_and(char::is_whitespace) {
        return None;
    }
    let token = &trimmed[index..];
    if token.chars().any(char::is_whitespace) {
        return None;
    }
    Some(token)
}

fn command_completion(usage: &str) -> String {
    let first = usage.split_whitespace().next().unwrap_or(usage);
    if usage.contains('[') || usage.contains('<') {
        format!("{first} ")
    } else {
        first.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMANDS: &[CommandSuggestionSpec] = &[
        CommandSuggestionSpec {
            usage: "/help",
            description: "show help",
        },
        CommandSuggestionSpec {
            usage: "/model [name]",
            description: "switch model",
        },
    ];

    fn files() -> Vec<String> {
        vec![
            "src/main.rs".into(),
            "src/model.rs".into(),
            "docs/guide.md".into(),
        ]
    }

    #[test]
    fn suggests_commands_at_start() {
        let result = suggestions("/he", 3, &files(), COMMANDS);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].kind, SuggestionKind::Command);
        assert_eq!(result[0].completion, "/help");
    }

    #[test]
    fn suggests_files_after_at_and_preserves_text_before() {
        let result = suggestions("read @src/mo", 12, &files(), COMMANDS);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].completion, "@src/model.rs ");
        assert_eq!(result[0].replace_chars, 7);
    }

    #[test]
    fn ignores_email_like_tokens() {
        let result = suggestions("mail user@src", 13, &files(), COMMANDS);
        assert!(result.is_empty());
    }

    #[test]
    fn command_with_arguments_gets_trailing_space() {
        let result = suggestions("/mo", 3, &files(), COMMANDS);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].completion, "/model ");
    }
}
