//! Presentation state for the TUI. Focused state types, helpers, and method
//! groups live in submodules and remain re-exported from this module.

use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::channel::{ApprovalInfo, UiEvent};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hilo_core::{
    agent::{CompactionOutcome, ToolScope, TurnOutcome},
    auth::{AuthEvent, AuthPrompt, LoginOutcome, PROVIDERS},
    config::{
        EditableSettings, KeyBindingsConfig, KeyChord, Theme, ThemeColorKey, parse_theme_color,
    },
    error::HiloError,
    interaction::{QuestionAnswer, QuestionRequest, QuestionResponse, UserQuestion},
    permission::ApprovalDecision,
    provider::TokenUsage,
    session::{EntryKind, Session, SessionMeta, SessionMetrics, SessionSearchHit},
    subagent::SubagentTaskSummary,
    tools::Risk,
};
use tokio::sync::oneshot;

mod actions;
mod auth;
mod commands;
mod composer;
mod events;
mod formatting;
mod global_keys;
mod helpers;
mod keys;
mod modals;
mod modals_state;
mod palette;
mod pricing;
mod question_auth_keys;
mod rename;
mod search;
mod selection;
mod session;
mod settings;
mod settings_keys;
mod transcript;
mod types;

pub use actions::{Action, Suggestion, SuggestionKind};
pub use composer::{
    LARGE_PASTE_CHARS, LARGE_PASTE_LINES, MAX_COMPOSER_UNDO, MAX_PASTE_CHARS, normalize_pasted_text,
};
pub(crate) use formatting::{
    extract_fenced_code_blocks, format_duration, format_tokens, token_summary,
};
pub(crate) use modals::risk_label;
pub use modals::{GitModal, PermissionsModal};
pub use settings::{SettingKind, SettingRow, SettingsState};
pub use types::{
    ComposerSnapshot, ForkEntry, PastedChunk, PendingApproval, PendingAuthPrompt, PendingQuestion,
    RenameState, Speaker, ToolPayload, ToolStatus, TranscriptEntry,
};

use formatting::format_estimated_cost;
use helpers::{bash_command_from_args, compaction_label, fork_preview, preview, tool_payload_for};
use types::ComposerEditKind;

#[cfg(test)]
mod model_picker_more_tests;
#[cfg(test)]
mod model_picker_tests;
#[cfg(test)]
mod test_support;

pub struct TuiState {
    pub entries: Vec<TranscriptEntry>,
    /// Cached rendered transcript blocks, invalidated by entry revisions.
    pub(crate) transcript_cache: RefCell<crate::tui::components::transcript::TranscriptCache>,
    pub streaming: String,
    pub reasoning: String,
    pub input: String,
    pub cursor: usize,
    /// Large paste blocks referenced by placeholder tokens in `input`.
    pub paste_chunks: Vec<PastedChunk>,
    /// Composer undo/redo history and the edit kind currently being coalesced.
    pub undo_stack: Vec<ComposerSnapshot>,
    pub redo_stack: Vec<ComposerSnapshot>,
    last_composer_edit: Option<ComposerEditKind>,
    pub running: bool,
    pub pending: Option<PendingApproval>,
    pub question: Option<PendingQuestion>,
    pub scroll_from_bottom: usize,
    pub tick: usize,
    pub status: String,
    pub project: String,
    pub endpoint: String,
    pub model: String,
    pub session_id: String,
    pub session_title: Option<String>,
    pub sessions: Vec<SessionMeta>,
    /// Full-text search excerpts for the saved-session picker, keyed by id.
    pub session_search_snippets: HashMap<String, String>,
    /// Active saved-session full-text query when opened from `/resume <text>`.
    pub session_search_query: Option<String>,
    pub session_picker_open: bool,
    pub session_picker_selected: usize,
    /// Case-insensitive filter applied to the saved-session picker.
    pub session_filter: String,
    /// Whether keystrokes currently edit the session-picker filter instead of
    /// triggering picker actions.
    pub session_picker_filtering: bool,
    /// Session id targeted by the picker's inline rename dialog; `None` means
    /// the rename dialog edits the active session.
    pub rename_target: Option<String>,
    pub session_delete_confirm: Option<String>,
    pub fork_picker_open: bool,
    pub fork_picker_selected: usize,
    pub fork_picker_entries: Vec<ForkEntry>,
    pub help_open: bool,
    pub mcp_open: bool,
    pub mcp_items: Vec<hilo_core::mcp::McpToolSummary>,
    pub mcp_selected: usize,
    pub resource_skills_tab: bool,
    pub resource_filter: String,
    pub help_scroll: usize,
    /// Open `/status` metrics overlay and its scroll offset.
    pub status_open: bool,
    pub status_scroll: usize,
    /// Open live `/trace` overlay and its recent records.
    pub trace_open: bool,
    pub trace_lines: Vec<hilo_core::trace::TraceRecord>,
    /// Keep the trace overlay pinned to the newest record while receiving.
    pub trace_follow: bool,
    /// Records scrolled up from the bottom of the live trace.
    pub trace_scroll: usize,
    /// Open `/tasks` modal for background subagent runs.
    pub tasks_open: bool,
    pub tasks: Vec<SubagentTaskSummary>,
    pub tasks_selected: usize,
    pub settings: SettingsState,
    pub endpoints: Vec<hilo_core::app::EndpointSummary>,
    pub palette_selected: usize,
    pub palette_dismissed: bool,
    pub show_reasoning: bool,
    pub model_picker_open: bool,
    pub model_picker_selected: usize,
    /// Endpoint selected in the picker's left column; the model list belongs to
    /// this endpoint. `None` means the picker is showing the active endpoint.
    pub model_picker_endpoint: Option<String>,
    pub model_picker_endpoint_selected: usize,
    pub project_branch: Option<String>,
    pub context_files: Vec<String>,
    /// Project-relative paths offered by `@file` mention completion.
    pub project_files: Vec<String>,
    pub skill_commands: Vec<(String, String)>,
    pub selected_entries: Option<(usize, usize)>,
    pub mouse_selection_anchor: Option<usize>,
    pub mouse_selection_moved: bool,
    pub diff_entry: Option<usize>,
    pub diff_scroll: usize,
    /// Latest working-tree summary, refreshed after edits and turns.
    pub git_status: Option<hilo_core::project::git::GitStatus>,
    /// Files the agent edited this session, derived from presentation diffs.
    pub agent_files: Vec<String>,
    pub git_modal: Option<GitModal>,
    /// Open `/permissions` modal: policy toggles plus session grant list.
    pub permissions_modal: Option<PermissionsModal>,
    pub models: Vec<String>,
    pub models_loading: bool,
    pub models_error: Option<String>,
    pub auth_prompt: Option<PendingAuthPrompt>,
    pub auth_busy: bool,
    /// A `/update` pull/rebuild/install task is running.
    pub update_busy: bool,
    pub rename: Option<RenameState>,
    pub focused_entry: usize,
    pub transcript_focus: bool,
    /// First Esc pressed while a turn is running: the next Esc confirms the
    /// cancel action. Cleared when another key is pressed, the tool finishes,
    /// or the turn ends.
    pub cancel_armed: bool,
    /// Whether the armed cancel targets the running tool (`true`) or the whole
    /// response/turn (`false`). Captured on the first Esc.
    pub cancel_tool_armed: bool,
    /// Steering messages submitted while a turn is running, delivered as soon
    /// as the agent preempts the active stream or tool.
    pub pending_steering: Vec<String>,
    /// Follow-up prompts typed while a turn is running, sent in order when it ends.
    pub prompt_queue: Vec<String>,
    /// Previously submitted prompts for Up/Down recall, oldest first.
    pub prompt_history: Vec<String>,
    /// Current position while browsing history; `None` means the draft.
    pub history_index: Option<usize>,
    /// Composer text saved before history browsing started.
    pub history_draft: String,
    /// Whether the transcript search prompt is open for typing.
    pub search_open: bool,
    /// Active transcript search query; highlights stay after the prompt closes.
    pub search_query: String,
    /// Transcript entry indices that match `search_query`, in display order.
    pub search_matches: Vec<usize>,
    /// Index into `search_matches` for the currently highlighted match.
    pub search_match_index: usize,
    /// Entry to scroll into view on the next render (consumed by transcript).
    pub scroll_to_entry: Option<usize>,
    /// Input tokens of the most recent model request (assembled context size).
    pub context_tokens: Option<u64>,
    /// Maximum context window for the active endpoint/model, from config or
    /// provider metadata.
    pub context_window: Option<usize>,
    /// Token usage accumulated across model requests in the current/last turn.
    pub turn_usage: TokenUsage,
    pub turn_started: Option<Instant>,
    pub turn_elapsed: Option<Duration>,
    /// Tool cards started in the current (or last) turn, including nested
    /// Code Mode calls.
    pub turn_tool_calls: usize,
    /// Cumulative completed-turn metrics restored from and persisted to the
    /// session metadata.
    pub session_metrics: SessionMetrics,
    /// Live progress for a foreground `/subagent` run, cleared when it ends.
    pub subagent: Option<SubagentProgressState>,
}

/// Live progress shown while a foreground `/subagent` run is active.
#[derive(Debug, Clone)]
pub struct SubagentProgressState {
    pub prompt: String,
    /// Role badge shown in the card header (for example `explore`).
    pub role: &'static str,
    /// Endpoint or `endpoint/model` target, when one was given.
    pub target: Option<String>,
    pub tools: usize,
    pub errors: usize,
    pub started: Instant,
}
#[cfg(test)]
mod call_tree_tests;
#[cfg(test)]
mod composer_edit_tests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod mention_tests;
#[cfg(test)]
mod paste_tests;
#[cfg(test)]
mod permissions_modal_tests;
#[cfg(test)]
mod queue_tests;
#[cfg(test)]
mod retry_tests;
#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod session_picker_upgrade_tests;
#[cfg(test)]
mod settings_key_routing_tests;
#[cfg(test)]
mod status_modal_tests;
#[cfg(test)]
mod theme_settings_tests;
#[cfg(test)]
mod trace_modal_tests;
#[cfg(test)]
mod update_command_tests;
