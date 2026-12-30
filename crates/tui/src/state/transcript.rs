//! Transcript entries, tools, compaction, and turn completion.

use super::*;

impl TuiState {
    pub(super) fn follow_output(&mut self) {
        if self.settings.values.auto_scroll {
            self.scroll_from_bottom = 0;
        }
    }
    pub fn push_user(&mut self, t: impl Into<String>) {
        self.entries.push(TranscriptEntry::new(Speaker::User, t));
        self.follow_output();
    }
    pub fn push_reasoning(&mut self, t: &str) {
        self.reasoning.push_str(t);
        self.follow_output();
    }
    pub fn push_stream(&mut self, t: &str) {
        self.flush_reasoning();
        self.streaming.push_str(t);
        self.follow_output();
    }
    /// Remove text and reasoning streamed by a failed provider attempt. Only
    /// trailing reasoning entries can belong to the in-flight attempt; earlier
    /// completed turns and tool cards stay in the transcript.
    pub fn discard_partial_response(&mut self) {
        self.streaming.clear();
        self.reasoning.clear();
        while self
            .entries
            .last()
            .is_some_and(|entry| entry.speaker == Speaker::Reasoning)
        {
            self.entries.pop();
        }
    }
    /// Remove reasoning from the current response when the provider repeated
    /// the same text as the visible answer. Keep the answer stream intact.
    pub fn discard_duplicate_reasoning(&mut self) {
        self.reasoning.clear();
        let answer = self.streaming.trim();
        if !answer.is_empty()
            && self.entries.last().is_some_and(|entry| {
                entry.speaker == Speaker::Reasoning && entry.text.trim() == answer
            })
        {
            self.entries.pop();
        }
    }
    pub fn flush_reasoning(&mut self) {
        let t = std::mem::take(&mut self.reasoning);
        if !t.trim().is_empty() {
            self.entries
                .push(TranscriptEntry::new(Speaker::Reasoning, t));
        }
    }
    pub fn flush_stream(&mut self) {
        self.flush_reasoning();
        let t = std::mem::take(&mut self.streaming);
        if !t.trim().is_empty() {
            self.entries
                .push(TranscriptEntry::new(Speaker::Assistant, t));
        }
    }
    pub fn start_tool(&mut self, id: &str, n: &str, a: &str) {
        self.start_tool_in(id, n, a, ToolScope::root());
    }

    pub fn start_tool_in(&mut self, id: &str, n: &str, a: &str, scope: ToolScope) {
        self.flush_stream();
        if let Some(entry) = self
            .entries
            .iter_mut()
            .rev()
            .find(|entry| entry.tool_call_id.as_deref() == Some(id))
        {
            entry.tool_status = Some(ToolStatus::Running);
            entry.tool_started_at = Some(Instant::now());
            entry.tool_parent_id = scope.parent_id;
            entry.tool_depth = scope.depth;
            entry.touch();
            return;
        }
        let mut e = TranscriptEntry::new(Speaker::Tool, format!("{n}  {a}"));
        e.tool_status = Some(ToolStatus::Running);
        e.tool_started_at = Some(Instant::now());
        e.tool_call_id = Some(id.to_string());
        e.tool_command = bash_command_from_args(n, a);
        e.tool_parent_id = scope.parent_id;
        e.tool_depth = scope.depth;
        self.entries.push(e);
        self.turn_tool_calls = self.turn_tool_calls.saturating_add(1);
        self.follow_output();
    }

    pub fn pending_tool(&mut self, id: &str, n: &str, a: &str) {
        self.pending_tool_in(id, n, a, ToolScope::root());
    }

    pub fn pending_tool_in(&mut self, id: &str, n: &str, a: &str, scope: ToolScope) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .rev()
            .find(|entry| entry.tool_call_id.as_deref() == Some(id))
        {
            entry.tool_status = Some(ToolStatus::PendingApproval);
            entry.tool_parent_id = scope.parent_id;
            entry.tool_depth = scope.depth;
            entry.touch();
            return;
        }
        let mut entry = TranscriptEntry::new(Speaker::Tool, format!("{n}  {a}"));
        entry.tool_status = Some(ToolStatus::PendingApproval);
        entry.tool_call_id = Some(id.to_string());
        entry.tool_command = bash_command_from_args(n, a);
        entry.tool_parent_id = scope.parent_id;
        entry.tool_depth = scope.depth;
        self.entries.push(entry);
        self.turn_tool_calls = self.turn_tool_calls.saturating_add(1);
        self.follow_output();
    }
    /// Track files edited by `write`/`edit` tool diffs for presentation only.
    /// Bash changes are discovered through the Git status snapshot instead.
    pub fn record_agent_files(&mut self, detail: &str) {
        for line in detail.lines() {
            let Some(path) = line
                .strip_prefix("+++ b/")
                .or_else(|| line.strip_prefix("--- a/"))
            else {
                continue;
            };
            let path = path.trim_start_matches("./");
            if !path.is_empty() && !self.agent_files.iter().any(|known| known == path) {
                self.agent_files.push(path.to_string());
            }
        }
    }

    pub fn finish_tool(
        &mut self,
        id: &str,
        n: &str,
        err: bool,
        p: &str,
        ui_detail: Option<String>,
    ) {
        self.finish_tool_in(id, n, err, p, ui_detail, ToolScope::root());
    }

    pub fn finish_tool_in(
        &mut self,
        id: &str,
        n: &str,
        err: bool,
        p: &str,
        ui_detail: Option<String>,
        scope: ToolScope,
    ) {
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        if !err && let Some(detail) = ui_detail.as_deref() {
            self.record_agent_files(detail);
        }
        let cancelled =
            err && (p == "cancelled" || p.trim_start().starts_with("tool call cancelled by user"));
        if let Some(e) = self
            .entries
            .iter_mut()
            .rev()
            .find(|e| e.tool_call_id.as_deref() == Some(id))
        {
            e.tool_elapsed = e.tool_started_at.take().map(|started| started.elapsed());
            e.tool_status = Some(if cancelled {
                ToolStatus::Cancelled
            } else if err {
                ToolStatus::Failed
            } else {
                ToolStatus::Done
            });
            e.tool_payload = tool_payload_for(n, ui_detail, p);
            if !p.is_empty() {
                e.text.push('\n');
                e.text.push_str(p);
            }
            e.touch();
        } else {
            let mut e = TranscriptEntry::new(Speaker::Tool, format!("{n}\n{p}"));
            e.tool_status = Some(if cancelled {
                ToolStatus::Cancelled
            } else if err {
                ToolStatus::Failed
            } else {
                ToolStatus::Done
            });
            e.tool_payload = tool_payload_for(n, ui_detail, p);
            e.tool_call_id = Some(id.to_string());
            e.tool_parent_id = scope.parent_id;
            e.tool_depth = scope.depth;
            self.entries.push(e);
            self.turn_tool_calls = self.turn_tool_calls.saturating_add(1);
        }
        self.follow_output();
    }
    /// Mark the input as busy while a `/compact` summary request is running.
    pub fn start_compaction(&mut self) {
        self.running = true;
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        self.turn_started = Some(Instant::now());
        self.turn_elapsed = None;
        self.status = "compacting…".into();
        self.turn_usage = TokenUsage::default();
        self.turn_tool_calls = 0;
    }

    /// Show that automatic compaction is running inside the current turn.
    pub fn start_auto_compaction(&mut self) {
        self.status = "compacting…".into();
    }

    /// Add the compaction divider after an automatic compaction completed
    /// without ending the running turn.
    pub fn finish_auto_compaction(&mut self, outcome: &CompactionOutcome) {
        self.context_tokens = None;
        self.entries.push(TranscriptEntry::new(
            Speaker::Divider,
            compaction_label(outcome),
        ));
        self.status = "working…".into();
        self.follow_output();
    }

    /// Report a recoverable automatic compaction failure; the turn continues.
    pub fn fail_auto_compaction(&mut self, message: &str) {
        self.status = format!("auto-compact failed: {message}");
    }

    /// Apply a compaction result: append the summary as visible context and
    /// release the input. Failures stay in the transcript so the session is
    /// unchanged and can be retried.
    pub fn finish_compaction(&mut self, result: hilo_core::Result<CompactionOutcome>) {
        self.running = false;
        self.turn_elapsed = self.turn_started.take().map(|started| started.elapsed());
        self.turn_tool_calls = 0;
        self.status = match result {
            Ok(outcome) => {
                self.context_tokens = None;
                self.entries.push(TranscriptEntry::new(
                    Speaker::Divider,
                    compaction_label(&outcome),
                ));
                self.entries.push(TranscriptEntry::new(
                    Speaker::System,
                    format!(
                        "Compacted context ({} entries summarized):\n{}",
                        outcome.entries_summarized, outcome.summary
                    ),
                ));
                self.follow_output();
                "context compacted".into()
            }
            Err(HiloError::Cancelled) => "compaction cancelled".into(),
            Err(error) => {
                self.entries.push(TranscriptEntry::new(
                    Speaker::Error,
                    format!("compact failed: {error}"),
                ));
                self.follow_output();
                "compact failed".into()
            }
        };
    }

    pub fn finish(&mut self, r: hilo_core::Result<TurnOutcome>) {
        self.flush_stream();
        self.running = false;
        self.subagent = None;
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        self.pending = None;
        self.question = None;
        self.turn_elapsed = self.turn_started.take().map(|started| started.elapsed());
        self.status = match r {
            Ok(o) => {
                if o.elapsed > Duration::ZERO {
                    self.session_metrics
                        .record(o.tool_calls, &o.total_usage, o.elapsed);
                }
                self.turn_tool_calls = o.tool_calls;
                self.turn_usage = o.total_usage;
                if let Some(input) = o.context_tokens {
                    self.context_tokens = Some(input);
                }
                self.turn_elapsed = Some(o.elapsed);
                let seconds = format_duration(o.elapsed);
                let tokens = token_summary(&self.turn_usage)
                    .map(|summary| format!(" · {summary}"))
                    .unwrap_or_default();
                let cost = self
                    .turn_cost()
                    .map(|cost| format!(" · est {cost}"))
                    .unwrap_or_default();
                if o.tool_calls == 0 {
                    format!("done{tokens}{cost} · {seconds}")
                } else {
                    format!(
                        "done · {} tool call(s){tokens}{cost} · {seconds}",
                        o.tool_calls
                    )
                }
            }
            Err(HiloError::Cancelled) => "interrupted".into(),
            Err(e) => {
                self.entries
                    .push(TranscriptEntry::new(Speaker::Error, e.to_string()));
                "error".into()
            }
        };
    }

    pub fn scroll_transcript(&mut self, toward_top: bool, amount: usize) {
        if toward_top {
            self.scroll_from_bottom = self.scroll_from_bottom.saturating_add(amount);
        } else {
            self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(amount);
        }
    }
}
