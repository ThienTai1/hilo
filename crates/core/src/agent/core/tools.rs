//! Tool call approval, execution, user questions, and Code Mode programs.

use super::helpers::trace_tool_outcome;
use serde_json::json;

use super::*;

impl Agent {
    /// Resolve, approve, and execute a single tool call.
    pub(super) async fn execute_call<U: AgentUi>(
        &self,
        call: &ToolCall,
        ui: &mut U,
        cancellation: &Cancellation,
        scope: ToolScope,
    ) -> Result<ToolOutcome> {
        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }
        let tool_generation = cancellation.tool_generation();

        // Code Mode: one tool replaces the list, and its nested calls come back
        // through this same method so permissions and presentation match.
        let is_program =
            self.runtime.tool_mode == ToolMode::Code && call.name == program::TOOL_NAME;
        let tool = self.tools.get(&call.name);

        if tool.is_none() && !is_program {
            let outcome = ToolOutcome::error(format!(
                "unknown tool '{}'; available tools: {}",
                call.name,
                self.tools.names().join(", ")
            ));
            trace_tool_outcome(call, &scope, &outcome, Instant::now());
            ui.on_tool_result(call, &outcome, scope.clone());
            return Ok(outcome);
        }

        // The script tool has no side effects of its own, so it is classified
        // read-only; every nested call is classified and approved separately.
        let risk = match &tool {
            Some(tool) => tool.risk(&call.arguments),
            None => program::risk(),
        };
        let tool_started = Instant::now();
        if trace::enabled() {
            trace::event(
                "tool.start",
                json!({
                    "tool": call.name,
                    "call": call.id,
                    "risk": risk,
                    "parent": scope.parent_id,
                    "depth": scope.depth,
                    "arguments": trace::preview(&call.arguments.to_string()),
                }),
            );
        }
        ui.on_tool_pending(call, scope.clone());

        match self.permissions.decide_for(&call.name, risk) {
            Decision::Allow => {}
            Decision::Ask => {
                let mut request = ApprovalRequest::new(call.name.clone(), risk, &call.arguments)
                    .with_working_dir(self.tool_context.working_dir.clone());
                if let Some(tool) = &tool
                    && let Some(detail) = tool.approval_preview(&self.tool_context, &call.arguments)
                {
                    request = request.with_ui_detail(detail);
                }
                let decision = tokio::select! {
                    _ = cancellation.cancelled() => {
                        ui.on_approval_closed(&request.id);
                        return Err(HiloError::Cancelled);
                    }
                    _ = cancellation.tool_cancelled(tool_generation) => {
                        ui.on_approval_closed(&request.id);
                        let outcome = ToolOutcome::error(TOOL_CANCELLED_RESULT);
                        ui.on_tool_result(call, &outcome, scope.clone());
                        return Ok(outcome);
                    }
                    result = tokio::time::timeout(
                        Duration::from_secs(self.runtime.approval_timeout_secs),
                        ui.approve(&request),
                    ) => {
                        match result {
                            Ok(decision) => decision,
                            Err(_) => {
                                ui.on_approval_closed(&request.id);
                                ApprovalDecision::Reject
                            }
                        }
                    }
                };

                if cancellation.is_cancelled() {
                    return Err(HiloError::Cancelled);
                }

                match decision {
                    ApprovalDecision::Allow => {}
                    ApprovalDecision::AlwaysAllow => self.permissions.grant(&call.name, risk),
                    ApprovalDecision::AlwaysAllowPersistent => {
                        self.permissions.grant_persistent(&call.name, risk)
                    }
                    ApprovalDecision::Reject => {
                        let outcome = ToolOutcome::error(format!(
                            "permission denied by user for tool '{}'",
                            call.name
                        ));
                        trace_tool_outcome(call, &scope, &outcome, tool_started);
                        ui.on_tool_result(call, &outcome, scope.clone());
                        return Ok(outcome);
                    }
                }
            }
            Decision::Deny => {
                let outcome =
                    ToolOutcome::error(format!("permission policy denied tool '{}'", call.name));
                trace_tool_outcome(call, &scope, &outcome, tool_started);
                ui.on_tool_result(call, &outcome, scope.clone());
                return Ok(outcome);
            }
        }

        if cancellation.is_cancelled() {
            return Err(HiloError::Cancelled);
        }
        if cancellation.tool_generation() != tool_generation {
            let outcome = ToolOutcome::error(TOOL_CANCELLED_RESULT);
            ui.on_tool_result(call, &outcome, scope.clone());
            return Ok(outcome);
        }

        ui.on_tool_start(call, scope.clone());
        let outcome = match tool {
            Some(tool) => {
                if let Some(question) = tool.question(&call.arguments) {
                    match question {
                        Ok(request) => {
                            self.ask_user(&request, ui, cancellation, tool_generation)
                                .await?
                        }
                        Err(message) => {
                            ToolOutcome::error(format!("invalid ask_user arguments: {message}"))
                        }
                    }
                } else {
                    let timeout = self.tool_context.timeout + Duration::from_secs(5);
                    tokio::select! {
                        _ = cancellation.cancelled() => {
                            return Err(HiloError::Cancelled);
                        }
                        _ = cancellation.tool_cancelled(tool_generation) => {
                            ToolOutcome::error(TOOL_CANCELLED_RESULT)
                        }
                        result = tokio::time::timeout(
                            timeout,
                            tool.execute(&self.tool_context, call.arguments.clone()),
                        ) => {
                            match result {
                                Ok(outcome) => outcome,
                                Err(_) => ToolOutcome::error(format!(
                                    "tool '{}' exceeded its {} second execution budget",
                                    call.name,
                                    timeout.as_secs()
                                )),
                            }
                        }
                    }
                }
            }
            None => {
                self.run_program(call, ui, cancellation, tool_generation, scope.clone())
                    .await?
            }
        };

        trace_tool_outcome(call, &scope, &outcome, tool_started);
        ui.on_tool_result(call, &outcome, scope.clone());
        Ok(outcome)
    }

    /// Show interactive questions through the UI and turn the answers into a
    /// structured tool result. Prompt time uses the approval timeout; dismissal
    /// is a recoverable error result while turn cancellation stays fatal.
    pub(super) async fn ask_user<U: AgentUi>(
        &self,
        request: &QuestionRequest,
        ui: &mut U,
        cancellation: &Cancellation,
        tool_generation: u64,
    ) -> Result<ToolOutcome> {
        let seconds = self.runtime.approval_timeout_secs;
        let response = tokio::select! {
            _ = cancellation.cancelled() => {
                ui.on_question_closed(&request.id);
                return Err(HiloError::Cancelled);
            }
            _ = cancellation.tool_cancelled(tool_generation) => {
                ui.on_question_closed(&request.id);
                return Ok(ToolOutcome::error(TOOL_CANCELLED_RESULT));
            }
            result = tokio::time::timeout(
                Duration::from_secs(seconds),
                ui.ask_user(request),
            ) => result,
        };
        if cancellation.is_cancelled() {
            ui.on_question_closed(&request.id);
            return Err(HiloError::Cancelled);
        }
        match response {
            Ok(Some(response)) => match serde_json::to_string_pretty(&response) {
                Ok(text) => Ok(ToolOutcome::ok(text)),
                Err(error) => Ok(ToolOutcome::error(format!(
                    "failed to encode user answers: {error}"
                ))),
            },
            Ok(None) => Ok(ToolOutcome::error(
                "the user dismissed the questions; no answers were provided",
            )),
            Err(_) => {
                ui.on_question_closed(&request.id);
                Ok(ToolOutcome::error(format!(
                    "the user did not answer within {seconds} seconds"
                )))
            }
        }
    }

    /// Run one Code Mode script. The interpreter runs on a blocking thread; it
    /// posts host calls here, and this task approves and executes each one with
    /// [`Agent::execute_call`], so nothing bypasses the permission layer.
    ///
    /// Presentation of this call itself (pending, start, result) is handled by
    /// the caller, exactly like a leaf tool.
    pub(super) async fn run_program<U: AgentUi>(
        &self,
        call: &ToolCall,
        ui: &mut U,
        cancellation: &Cancellation,
        tool_generation: u64,
        scope: ToolScope,
    ) -> Result<ToolOutcome> {
        let Some(code) = call
            .arguments
            .get("code")
            .and_then(serde_json::Value::as_str)
        else {
            return Ok(ToolOutcome::error(
                "execute: missing required 'code' argument",
            ));
        };
        let code = code.to_string();

        let limits = program::limits(&self.runtime);
        let names = self.tools.names();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<program::HostCall>();
        // The interpreter only understands one cancellation flag, so bridge
        // both turn abort and cancel-current-tool requests into a script-local
        // signal. That keeps the outer turn alive when only the tool is
        // cancelled.
        let script_cancel = Cancellation::new();
        let bridge = {
            let turn_cancel = cancellation.clone();
            let script_cancel = script_cancel.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = turn_cancel.cancelled() => script_cancel.cancel(),
                    _ = turn_cancel.tool_cancelled(tool_generation) => script_cancel.cancel(),
                }
            })
        };
        let mut handle = tokio::task::spawn_blocking(move || {
            let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
            program::run(&code, &name_refs, tx, limits, script_cancel)
        });

        let finished = loop {
            tokio::select! {
                Some(host) = rx.recv() => {
                    if cancellation.is_cancelled() || host.name == program::TOOL_NAME {
                        let message = if host.name == program::TOOL_NAME {
                            "a script cannot call 'execute'"
                        } else {
                            "turn cancelled"
                        };
                        let _ = host.reply.send(program::HostReply::error(message));
                        continue;
                    }

                    let nested = ToolCall {
                        id: crate::provider::types::new_call_id(),
                        name: host.name,
                        arguments: host.arguments,
                    };
                    let nested_scope = scope.nested(&call.id);
                    // Boxed to break the async recursion between this method and
                    // the nested call it performs.
                    let reply = match Box::pin(self.execute_call(
                        &nested,
                        ui,
                        cancellation,
                        nested_scope,
                    ))
                    .await
                    {
                        Ok(outcome) if outcome.is_error => program::HostReply::error(outcome.content),
                        Ok(outcome) => program::HostReply {
                            content: outcome.content,
                            is_error: false,
                        },
                        Err(HiloError::Cancelled) => program::HostReply::error("turn cancelled"),
                        Err(error) => return Err(error),
                    };
                    let _ = host.reply.send(reply);
                }
                done = &mut handle => {
                    break done;
                }
            }
        };

        bridge.abort();
        if cancellation.is_cancelled() {
            ui.on_tool_cancelled(call, scope.clone());
            return Err(HiloError::Cancelled);
        }
        if cancellation.tool_generation() != tool_generation {
            return Ok(ToolOutcome::error(TOOL_CANCELLED_RESULT));
        }

        let outcome = match finished {
            Ok(Ok(output)) => ToolOutcome::ok(output.text),
            Ok(Err(program::ProgramError::Cancelled)) => {
                ui.on_tool_cancelled(call, scope.clone());
                return Err(HiloError::Cancelled);
            }
            Ok(Err(program::ProgramError::Failed(message))) => {
                ToolOutcome::error(format!("execute failed: {message}"))
            }
            Err(error) => ToolOutcome::error(format!("execute task failed: {error}")),
        };

        Ok(outcome)
    }
}
