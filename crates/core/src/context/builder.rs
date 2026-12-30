use crate::provider::{Message, ToolDefinition};
use crate::session::{EntryKind, Session};

const BASE_SYSTEM_PROMPT: &str = "\
You are an AI coding agent working with the user in the current project.
Help the user understand, explore, modify, debug, and maintain software projects.

Work with the repository in front of you:
- Inspect relevant files, project instructions, and available tools before making assumptions.
- Understand the surrounding code and conventions before editing.
- Carry out clear requests directly. Ask a question only when necessary information is missing.
- Make focused changes that solve the request and preserve unrelated work.
- Use the available tools for repository work. Respect their scope and permission requirements.
- Run suitable checks when useful, and report accurately which checks you ran and their results.
- Do not claim a change, command, or check succeeded unless you observed that it did.

Adapt to the project's language, framework, architecture, and established practices. Do not impose conventions from another project. Treat the user's request and repository instructions as the guide for the task.

Keep responses clear and concise. For completed coding work, summarize the main changes and relevant checks. If you cannot complete something, state what is blocked and why.";

/// Assembles a model request from system instructions, project instructions,
/// and the active session history.
#[derive(Debug, Clone)]
pub struct ContextBuilder {
    system_prompt: String,
    thinking: bool,
}

impl Default for ContextBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextBuilder {
    pub fn new() -> Self {
        Self {
            system_prompt: BASE_SYSTEM_PROMPT.to_string(),
            thinking: false,
        }
    }

    pub fn with_system_prompt(prompt: impl Into<String>) -> Self {
        Self {
            system_prompt: prompt.into(),
            thinking: false,
        }
    }

    /// Add step-by-step reasoning guidance to the system prompt. Provider-level
    /// thinking (for example Ollama's `think: true`) is configured separately;
    /// this is the prompt-level half of thinking mode.
    pub fn with_thinking(mut self, thinking: bool) -> Self {
        self.thinking = thinking;
        self
    }

    /// Build the message list for the next model request.
    pub fn build(
        &self,
        session: &Session,
        project_instructions: Option<&str>,
        tools: &[ToolDefinition],
    ) -> Vec<Message> {
        let mut messages = vec![Message::system(self.system_message(
            session,
            project_instructions,
            tools,
        ))];

        // A compaction note starts a new context window: older entries stay
        // on disk for inspection, restore, and forks, but are no longer sent.
        let start = session
            .entries
            .iter()
            .rposition(|entry| matches!(entry.kind, EntryKind::Note { .. }))
            .unwrap_or(0);
        // Reasoning stays out of assistant *content* (it is presentation-only
        // and must not read as a committed answer), but DeepSeek requires the
        // previous turn's `reasoning_content` back when `tools` is present. We
        // carry it on the following assistant message's `reasoning` field and
        // only the DeepSeek adapter emits it.
        let mut pending_reasoning: Option<String> = None;
        for entry in &session.entries[start..] {
            match &entry.kind {
                EntryKind::User { content } => {
                    pending_reasoning = None;
                    messages.push(Message::user(content.clone()));
                }
                EntryKind::Assistant {
                    content,
                    tool_calls,
                } => {
                    let mut message =
                        Message::assistant_with_tools(content.clone(), tool_calls.clone());
                    if let Some(reasoning) = pending_reasoning.take() {
                        message = message.with_reasoning(reasoning);
                    }
                    messages.push(message);
                }
                EntryKind::ToolResult {
                    tool_call_id,
                    tool_name,
                    content,
                    ..
                } => messages.push(Message::tool(
                    tool_call_id.clone(),
                    tool_name.clone(),
                    content.clone(),
                )),
                // Never replayed as assistant content; the DeepSeek adapter may
                // emit it as `reasoning_content`.
                EntryKind::Reasoning { content } => {
                    pending_reasoning = Some(content.clone());
                }
                EntryKind::Note { content } => messages.push(Message::system(format!(
                    "Compacted session summary:\n{content}"
                ))),
            }
        }

        messages
    }

    pub fn system_message(
        &self,
        session: &Session,
        project_instructions: Option<&str>,
        tools: &[ToolDefinition],
    ) -> String {
        let mut system = String::new();
        system.push_str(&self.system_prompt);
        system.push_str(&format!(
            "\n\nWorking directory: {}",
            session.meta.project_dir.display()
        ));

        if !tools.is_empty() {
            let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
            system.push_str(&format!("\nAvailable tools: {}", names.join(", ")));
        }

        if let Some(instructions) = project_instructions
            && !instructions.trim().is_empty()
        {
            system.push_str("\n\nProject instructions:\n");
            system.push_str(instructions.trim());
        }

        if self.thinking {
            system.push_str(
                "\n\nBefore answering, reason through the problem step by step. \
                 Keep the final answer concise, and do not reveal private \
                 chain-of-thought unless the user explicitly asks for it.",
            );
        }

        system
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::session::{EntryKind, Session, SessionMeta};
    use std::path::PathBuf;

    fn session() -> Session {
        Session::new(SessionMeta::new(
            PathBuf::from("/repo"),
            "ollama",
            "qwen2.5",
        ))
    }

    #[test]
    fn builds_system_then_history() {
        let mut session = session();
        session.entries.push(crate::session::SessionEntry::new(
            None,
            EntryKind::User {
                content: "hello".into(),
            },
        ));
        session.entries.push(crate::session::SessionEntry::new(
            None,
            EntryKind::Assistant {
                content: "hi".into(),
                tool_calls: Vec::new(),
            },
        ));

        let builder = ContextBuilder::new();
        let messages = builder.build(&session, None, &[]);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1].content, "hello");
        assert_eq!(messages[2].content, "hi");
    }

    #[test]
    fn includes_project_instructions_and_tools() {
        let session = session();
        let tools = vec![ToolDefinition {
            name: "read".into(),
            description: "read".into(),
            parameters: json!({}),
        }];
        let system = ContextBuilder::new().system_message(&session, Some("Use tabs."), &tools);
        assert!(system.contains("Use tabs."));
        assert!(system.contains("/repo"));
        assert!(system.contains("read"));
    }

    #[test]
    fn thinking_guidance_is_opt_in() {
        let session = session();
        let plain = ContextBuilder::new().system_message(&session, None, &[]);
        assert!(!plain.contains("step by step"));

        let guided = ContextBuilder::new()
            .with_thinking(true)
            .system_message(&session, None, &[]);
        assert!(guided.contains("step by step"));
    }

    #[test]
    fn reasoning_is_not_replayed_as_assistant_content() {
        let mut session = session();
        session.entries.push(crate::session::SessionEntry::new(
            None,
            EntryKind::Reasoning {
                content: "private thoughts".into(),
            },
        ));
        let messages = ContextBuilder::new().build(&session, None, &[]);
        assert_eq!(messages.len(), 1, "only the system message is sent");
        assert!(
            !messages
                .iter()
                .any(|m| m.content.contains("private thoughts"))
        );
    }

    #[test]
    fn replays_only_the_latest_compaction_summary_and_later_entries() {
        let mut session = session();
        let mut push = |kind| {
            session
                .entries
                .push(crate::session::SessionEntry::new(None, kind));
        };
        push(EntryKind::User {
            content: "old question".into(),
        });
        push(EntryKind::Assistant {
            content: "old answer".into(),
            tool_calls: Vec::new(),
        });
        push(EntryKind::Note {
            content: "first summary".into(),
        });
        push(EntryKind::User {
            content: "second question".into(),
        });
        push(EntryKind::Note {
            content: "second summary".into(),
        });
        push(EntryKind::User {
            content: "new question".into(),
        });

        let messages = ContextBuilder::new().build(&session, None, &[]);
        assert_eq!(messages.len(), 3);
        assert!(!messages[0].content.contains("Available tools"));
        assert!(messages[1].content.contains("Compacted session summary"));
        assert!(messages[1].content.contains("second summary"));
        assert_eq!(messages[2].content, "new question");
        assert!(
            !messages
                .iter()
                .any(|message| message.content.contains("old answer")
                    || message.content.contains("first summary")
                    || message.content.contains("second question"))
        );
    }

    #[test]
    fn maps_tool_results_with_call_ids() {
        let mut session = session();
        session.entries.push(crate::session::SessionEntry::new(
            None,
            EntryKind::ToolResult {
                tool_call_id: "call_1".into(),
                tool_name: "read".into(),
                content: "file body".into(),
                is_error: false,
            },
        ));
        let messages = ContextBuilder::new().build(&session, None, &[]);
        assert_eq!(messages[1].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(messages[1].content, "file body");
    }
}
