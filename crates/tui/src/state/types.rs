//! Presentation types stored by the TUI state.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    User,
    Assistant,
    Reasoning,
    Tool,
    System,
    Error,
    /// Full-width rule marking an automatic or manual compaction boundary.
    Divider,
}
/// Lifecycle of a tool card. Replaces the four independent status booleans so
/// the states cannot conflict and the renderer can match exhaustively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    PendingApproval,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl ToolStatus {
    /// The tool is still in flight (approval prompt or execution).
    pub fn is_active(self) -> bool {
        matches!(self, Self::PendingApproval | Self::Running)
    }

    /// The tool finished without being cancelled or failing.
    pub fn is_success(self) -> bool {
        matches!(self, Self::Done)
    }

    /// The tool finished with a failure (but not a cancellation).
    pub fn is_failure(self) -> bool {
        matches!(self, Self::Failed)
    }

    /// The tool can be retried from its saved bash command.
    pub fn is_retryable(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled)
    }
}

/// Presentation payload for a finished tool: command/read output or a diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolPayload {
    Text { detail: String },
    Diff { path: Option<String>, body: String },
}

#[derive(Debug, Clone)]
pub struct TranscriptEntry {
    pub speaker: Speaker,
    pub text: String,
    pub expanded: bool,
    /// Typed result payload; `None` until a result arrives.
    pub tool_payload: Option<ToolPayload>,
    pub tool_call_id: Option<String>,
    /// Lifecycle; ignored for non-tool entries.
    pub tool_status: Option<ToolStatus>,
    /// Original bash command for retrying a failed/cancelled tool card.
    pub tool_command: Option<String>,
    pub tool_started_at: Option<Instant>,
    pub tool_elapsed: Option<Duration>,
    /// Position in the tool call tree: root tools have depth 0 and no parent;
    /// Code Mode host calls carry the parent call id and nested depth.
    pub tool_parent_id: Option<String>,
    pub tool_depth: usize,
    /// Bumped whenever text or presentation fields change so the transcript
    /// render cache can reuse unchanged blocks across frames.
    pub(crate) revision: u64,
}
impl TranscriptEntry {
    pub(crate) fn new(s: Speaker, t: impl Into<String>) -> Self {
        Self {
            speaker: s,
            text: t.into(),
            expanded: false,
            tool_payload: None,
            tool_call_id: None,
            tool_status: None,
            tool_command: None,
            tool_started_at: None,
            tool_elapsed: None,
            tool_parent_id: None,
            tool_depth: 0,
            revision: 0,
        }
    }

    pub(crate) fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Status of a tool card; non-tool entries have no status.
    pub fn tool_status(&self) -> ToolStatus {
        self.tool_status.unwrap_or(ToolStatus::Done)
    }

    /// The unified diff for `edit`/`write` cards, when one was captured.
    pub fn diff_detail(&self) -> Option<&str> {
        match self.tool_payload.as_ref() {
            Some(ToolPayload::Diff { body, .. }) => Some(body.as_str()),
            _ => None,
        }
    }

    /// Path for a diff payload, if it carries one.
    pub fn diff_path(&self) -> Option<&str> {
        match self.tool_payload.as_ref() {
            Some(ToolPayload::Diff { path, .. }) => path.as_deref(),
            _ => None,
        }
    }

    /// Human-readable result lines shown when the card is expanded.
    pub fn detail_lines(&self) -> Vec<&str> {
        match self.tool_payload.as_ref() {
            Some(ToolPayload::Text { detail }) => detail.lines().collect(),
            _ => Vec::new(),
        }
    }

    /// Take the result line from the entry text (the content after the first
    /// newline) for entries created without a typed payload.
    pub fn raw_detail(&self) -> &str {
        self.text
            .split_once('\n')
            .map(|(_, detail)| detail)
            .unwrap_or("")
    }
}
/// One forkable point in the persisted session, shown in the message picker.
#[derive(Debug, Clone)]
pub struct ForkEntry {
    /// Zero-based index into the persisted session entries.
    pub entry_index: usize,
    pub role: &'static str,
    pub preview: String,
}

impl ForkEntry {
    pub fn from_session(session: &Session) -> Vec<Self> {
        session
            .entries
            .iter()
            .enumerate()
            .map(|(entry_index, entry)| {
                let (role, preview) = match &entry.kind {
                    EntryKind::User { content } => ("user", fork_preview(content)),
                    EntryKind::Assistant {
                        content,
                        tool_calls,
                    } => {
                        let text = if content.trim().is_empty() && !tool_calls.is_empty() {
                            let names = tool_calls
                                .iter()
                                .map(|call| call.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            format!("tool call: {names}")
                        } else {
                            content.clone()
                        };
                        ("assistant", fork_preview(&text))
                    }
                    EntryKind::ToolResult {
                        tool_name, content, ..
                    } => ("tool", fork_preview(&format!("{tool_name}: {content}"))),
                    EntryKind::Reasoning { content } => ("reasoning", fork_preview(content)),
                    EntryKind::Note { content } => ("note", fork_preview(content)),
                };
                Self {
                    entry_index,
                    role,
                    preview,
                }
            })
            .collect()
    }
}

pub struct PendingApproval {
    pub info: ApprovalInfo,
    pub respond: oneshot::Sender<ApprovalDecision>,
}

/// Active multi-question prompt. Questions are answered in order; a single
/// question can be single-select or multi-select with an optional custom /
/// follow-up answer.
pub struct PendingQuestion {
    pub request: QuestionRequest,
    pub index: usize,
    pub selected: usize,
    pub checked: Vec<Vec<bool>>,
    pub custom: Vec<Option<String>>,
    pub editing: bool,
    pub input: String,
    pub cursor: usize,
    pub notice: Option<String>,
    pub respond: oneshot::Sender<Option<QuestionResponse>>,
}

impl PendingQuestion {
    pub fn new(
        request: QuestionRequest,
        respond: oneshot::Sender<Option<QuestionResponse>>,
    ) -> Self {
        let checked = request
            .questions
            .iter()
            .map(|question| vec![false; question.options.len()])
            .collect();
        let custom = vec![None; request.questions.len()];
        Self {
            request,
            index: 0,
            selected: 0,
            checked,
            custom,
            editing: false,
            input: String::new(),
            cursor: 0,
            notice: None,
            respond,
        }
    }

    pub fn current(&self) -> &UserQuestion {
        &self.request.questions[self.index]
    }

    pub fn row_count(&self) -> usize {
        let question = self.current();
        question.options.len() + usize::from(question.allow_custom)
    }

    pub fn is_custom_row(&self) -> bool {
        let question = self.current();
        question.allow_custom && self.selected == question.options.len()
    }

    /// Move to the next question; true means this was the last question and
    /// the response is ready to submit.
    pub fn advance(&mut self) -> bool {
        if self.index + 1 < self.request.questions.len() {
            self.index += 1;
            self.selected = 0;
            self.editing = false;
            self.input.clear();
            self.cursor = 0;
            self.notice = None;
            false
        } else {
            true
        }
    }

    pub fn answer(&self) -> QuestionResponse {
        let answers = self
            .request
            .questions
            .iter()
            .enumerate()
            .map(|(index, question)| {
                let selected = question
                    .options
                    .iter()
                    .zip(self.checked[index].iter())
                    .filter(|(_, checked)| **checked)
                    .map(|(option, _)| option.label.clone())
                    .collect();
                let custom = self.custom[index].clone();
                QuestionAnswer {
                    header: question.header.clone(),
                    question: question.question.clone(),
                    selected,
                    custom,
                }
            })
            .collect();
        QuestionResponse { answers }
    }
}

pub struct PendingAuthPrompt {
    pub prompt: AuthPrompt,
    pub input: String,
    pub selected: usize,
    pub respond: oneshot::Sender<hilo_core::Result<String>>,
}
/// Editable title shown by the `/rename` dialog.
#[derive(Debug, Clone)]
pub struct RenameState {
    pub input: String,
    pub cursor: usize,
}

/// A large pasted block stored out-of-band while the composer displays a
/// compact placeholder token. The token is expanded back to `text` before a
/// prompt is queued or submitted, so the model always receives the full paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedChunk {
    pub token: String,
    pub text: String,
}

/// Point-in-time composer contents stored on the undo/redo stacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerSnapshot {
    pub input: String,
    pub cursor: usize,
    pub paste_chunks: Vec<PastedChunk>,
}

/// Adjacent edits of the same kind collapse into one undo step so typing or
/// holding Backspace does not require one Ctrl+Z per character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerEditKind {
    Typing,
    Deleting,
}
