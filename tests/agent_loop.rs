use std::{
    collections::VecDeque,
    future::pending,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use futures_util::stream;
use serde_json::json;

use hilo::{
    agent::{Agent, AgentUi, Cancellation, CompactionOutcome, ToolScope},
    config::{Config, PermissionConfig, RuntimeConfig, ToolMode},
    context::ContextBuilder,
    error::HiloError,
    interaction::{QuestionAnswer, QuestionRequest, QuestionResponse},
    permission::{ApprovalDecision, ApprovalRequest, PermissionLayer},
    provider::{
        ChatRequest, ChatResponse, Provider, ProviderStream, StreamEvent, TokenUsage, ToolCall,
    },
    session::{Session, SessionStore},
    tools::{ToolContext, ToolOutcome, default_registry},
};

struct MockProvider {
    responses: Mutex<VecDeque<ChatResponse>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl MockProvider {
    fn new(responses: Vec<ChatResponse>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn next(&self) -> ChatResponse {
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("mock provider ran out of responses")
    }

    fn record(&self, request: ChatRequest) {
        self.requests.lock().unwrap().push(request);
    }
}

#[async_trait]
impl Provider for MockProvider {
    fn name(&self) -> &str {
        "mock"
    }

    fn model(&self) -> &str {
        "mock-model"
    }

    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn chat(&self, request: ChatRequest) -> hilo::Result<ChatResponse> {
        self.record(request);
        Ok(self.next())
    }

    async fn stream_chat(&self, request: ChatRequest) -> hilo::Result<ProviderStream> {
        self.record(request);
        let response = self.next();
        let mut events = Vec::new();
        if !response.reasoning.is_empty() {
            events.push(StreamEvent::Reasoning(response.reasoning.clone()));
        }
        if !response.content.is_empty() {
            events.push(StreamEvent::Text(response.content.clone()));
        }
        for call in response.tool_calls.clone() {
            events.push(StreamEvent::ToolCall(call));
        }
        events.push(StreamEvent::Usage(response.usage.clone()));
        events.push(StreamEvent::Done {
            finish_reason: Some("stop".to_string()),
        });
        Ok(Box::pin(stream::iter(
            events.into_iter().map(Ok::<_, HiloError>),
        )))
    }
}

/// First attempt streams partial text and reasoning, then fails with a
/// retryable finish reason; the second attempt succeeds.
struct RetryingPartialProvider {
    attempts: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl Provider for RetryingPartialProvider {
    fn name(&self) -> &str {
        "mock"
    }

    fn model(&self) -> &str {
        "mock-model"
    }

    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn chat(&self, _request: ChatRequest) -> hilo::Result<ChatResponse> {
        Ok(ChatResponse::default())
    }

    async fn stream_chat(&self, _request: ChatRequest) -> hilo::Result<ProviderStream> {
        let attempt = self
            .attempts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let events: Vec<hilo::Result<StreamEvent>> = if attempt == 0 {
            vec![
                Ok(StreamEvent::Reasoning("stale reasoning".to_string())),
                Ok(StreamEvent::Text("stale partial".to_string())),
                Ok(StreamEvent::Done {
                    finish_reason: Some("error".to_string()),
                }),
            ]
        } else {
            vec![
                Ok(StreamEvent::Reasoning("fresh reasoning".to_string())),
                Ok(StreamEvent::Text("fresh answer".to_string())),
                Ok(StreamEvent::Done {
                    finish_reason: Some("stop".to_string()),
                }),
            ]
        };
        Ok(Box::pin(stream::iter(events)))
    }
}

/// Always ends the stream with a content-filter stop reason.
struct ContentFilterProvider {
    attempts: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl Provider for ContentFilterProvider {
    fn name(&self) -> &str {
        "mock"
    }

    fn model(&self) -> &str {
        "mock-model"
    }

    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn chat(&self, _request: ChatRequest) -> hilo::Result<ChatResponse> {
        Ok(ChatResponse::default())
    }

    async fn stream_chat(&self, _request: ChatRequest) -> hilo::Result<ProviderStream> {
        self.attempts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let events: Vec<hilo::Result<StreamEvent>> = vec![
            Ok(StreamEvent::Text("filtered partial".to_string())),
            Ok(StreamEvent::Done {
                finish_reason: Some("content_filter".to_string()),
            }),
        ];
        Ok(Box::pin(stream::iter(events)))
    }
}

/// Ends immediately without any event or finish reason.
struct EmptyStreamProvider {
    attempts: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl Provider for EmptyStreamProvider {
    fn name(&self) -> &str {
        "mock"
    }

    fn model(&self) -> &str {
        "mock-model"
    }

    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn chat(&self, _request: ChatRequest) -> hilo::Result<ChatResponse> {
        Ok(ChatResponse::default())
    }

    async fn stream_chat(&self, _request: ChatRequest) -> hilo::Result<ProviderStream> {
        self.attempts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Box::pin(stream::empty()))
    }
}

/// Reports a large endpoint default output cap while returning an empty,
/// length-truncated compaction summary first and a real summary on retry.
struct LargeDefaultCompactionProvider {
    requests: Mutex<Vec<ChatRequest>>,
    calls: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl Provider for LargeDefaultCompactionProvider {
    fn name(&self) -> &str {
        "mock"
    }

    fn model(&self) -> &str {
        "mock-model"
    }

    fn kind(&self) -> &'static str {
        "mock"
    }

    fn default_max_tokens(&self) -> Option<u32> {
        Some(32_768)
    }

    async fn chat(&self, request: ChatRequest) -> hilo::Result<ChatResponse> {
        self.requests.lock().unwrap().push(request);
        let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if call == 0 {
            Ok(ChatResponse {
                content: String::new(),
                finish_reason: Some("length".to_string()),
                ..ChatResponse::default()
            })
        } else {
            Ok(final_response("budgeted summary"))
        }
    }

    async fn stream_chat(&self, _request: ChatRequest) -> hilo::Result<ProviderStream> {
        Ok(Box::pin(stream::empty()))
    }
}

/// Emits one text fragment and then waits forever, so cancellation has a
/// stable point to interrupt.
struct SlowProvider;

#[async_trait]
impl Provider for SlowProvider {
    fn name(&self) -> &str {
        "slow"
    }

    fn model(&self) -> &str {
        "slow-model"
    }

    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn chat(&self, _request: ChatRequest) -> hilo::Result<ChatResponse> {
        Ok(ChatResponse::default())
    }

    async fn stream_chat(&self, _request: ChatRequest) -> hilo::Result<ProviderStream> {
        let stream = async_stream::stream! {
            yield Ok(StreamEvent::Text("partial".to_string()));
            tokio::time::sleep(Duration::from_secs(60)).await;
            yield Ok(StreamEvent::Done {
                finish_reason: Some("stop".to_string()),
            });
        };
        Ok(Box::pin(stream))
    }
}

/// Hangs before returning a stream, like an endpoint still loading a model or
/// waiting to flush response headers.
struct PendingRequestProvider;

#[async_trait]
impl Provider for PendingRequestProvider {
    fn name(&self) -> &str {
        "pending"
    }

    fn model(&self) -> &str {
        "pending-model"
    }

    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn chat(&self, _request: ChatRequest) -> hilo::Result<ChatResponse> {
        pending::<()>().await;
        unreachable!()
    }

    async fn stream_chat(&self, _request: ChatRequest) -> hilo::Result<ProviderStream> {
        pending::<()>().await;
        unreachable!()
    }
}

struct TestUi {
    text: String,
    reasoning: String,
    discarded: usize,
    reasoning_discarded: usize,
    approvals: Vec<String>,
    previews: Vec<Option<String>>,
    closed: Vec<String>,
    results: Vec<(String, bool)>,
    tool_starts: Vec<(String, ToolScope)>,
    decision: ApprovalDecision,
    hang: bool,
    question_response: Option<QuestionResponse>,
    questions: Vec<QuestionRequest>,
    questions_closed: Vec<String>,
    hang_question: bool,
    compactions: Vec<CompactionOutcome>,
    compaction_failures: Vec<String>,
}

impl Default for TestUi {
    fn default() -> Self {
        Self {
            text: String::new(),
            reasoning: String::new(),
            discarded: 0,
            reasoning_discarded: 0,
            approvals: Vec::new(),
            previews: Vec::new(),
            closed: Vec::new(),
            results: Vec::new(),
            tool_starts: Vec::new(),
            decision: ApprovalDecision::Allow,
            hang: false,
            question_response: None,
            questions: Vec::new(),
            questions_closed: Vec::new(),
            hang_question: false,
            compactions: Vec::new(),
            compaction_failures: Vec::new(),
        }
    }
}

#[async_trait]
impl AgentUi for TestUi {
    fn on_reasoning(&mut self, text: &str) {
        self.reasoning.push_str(text);
    }

    fn on_text(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn on_response_discarded(&mut self) {
        self.text.clear();
        self.reasoning.clear();
        self.discarded += 1;
    }

    fn on_reasoning_discarded(&mut self) {
        self.reasoning.clear();
        self.reasoning_discarded += 1;
    }

    fn on_tool_start(&mut self, call: &ToolCall, scope: ToolScope) {
        self.tool_starts.push((call.name.clone(), scope));
    }

    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome, _scope: ToolScope) {
        self.results.push((call.name.clone(), outcome.is_error));
    }

    fn on_approval_closed(&mut self, request_id: &str) {
        self.closed.push(request_id.to_string());
    }

    fn on_question_closed(&mut self, request_id: &str) {
        self.questions_closed.push(request_id.to_string());
    }

    fn on_compaction_finished(&mut self, outcome: &CompactionOutcome) {
        self.compactions.push(outcome.clone());
    }

    fn on_compaction_failed(&mut self, message: &str) {
        self.compaction_failures.push(message.to_string());
    }

    async fn ask_user(&mut self, request: &QuestionRequest) -> Option<QuestionResponse> {
        self.questions.push(request.clone());
        if self.hang_question {
            pending::<()>().await;
        }
        self.question_response.clone()
    }

    async fn approve(&mut self, request: &ApprovalRequest) -> ApprovalDecision {
        self.approvals.push(request.summary.clone());
        self.previews.push(request.ui_detail.clone());
        if self.hang {
            pending::<()>().await;
        }
        self.decision
    }
}

fn build_agent(provider: Arc<dyn Provider>, project: &Path, runtime: RuntimeConfig) -> Agent {
    build_agent_with_permissions(provider, project, runtime, PermissionConfig::default())
}

fn build_agent_with_permissions(
    provider: Arc<dyn Provider>,
    project: &Path,
    runtime: RuntimeConfig,
    permissions: PermissionConfig,
) -> Agent {
    let config = Config {
        runtime: runtime.clone(),
        permissions,
        ..Config::default()
    };
    Agent::new(
        provider,
        Arc::new(default_registry()),
        PermissionLayer::new(config.permissions.clone()),
        ContextBuilder::new(),
        runtime.clone(),
        ToolContext::new(project.to_path_buf(), &runtime),
    )
}

fn setup() -> (tempfile::TempDir, SessionStore, Session) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let session = store.create(project, "mock", "mock-model").unwrap();
    (dir, store, session)
}

fn with_usage(mut response: ChatResponse, input: u64, output: u64) -> ChatResponse {
    response.usage = TokenUsage {
        input_tokens: Some(input),
        output_tokens: Some(output),
    };
    response
}

fn response_with_tool(call: ToolCall) -> ChatResponse {
    ChatResponse {
        content: String::new(),
        reasoning: String::new(),
        tool_calls: vec![call],
        usage: TokenUsage::default(),
        finish_reason: Some("tool_calls".to_string()),
    }
}

fn final_response(text: &str) -> ChatResponse {
    ChatResponse {
        content: text.to_string(),
        ..ChatResponse::default()
    }
}

fn bash_call(id: &str) -> ToolCall {
    ToolCall {
        id: id.to_string(),
        name: "bash".to_string(),
        arguments: json!({ "command": "echo hi" }),
    }
}

fn ask_user_call(id: &str) -> ToolCall {
    ToolCall {
        id: id.to_string(),
        name: "ask_user".to_string(),
        arguments: json!({
            "questions": [{
                "header": "Database",
                "question": "Which database should I use?",
                "options": [
                    { "label": "SQLite", "description": "Local and simple" },
                    { "label": "PostgreSQL" }
                ]
            }]
        }),
    }
}

fn question_response() -> QuestionResponse {
    QuestionResponse {
        answers: vec![QuestionAnswer {
            header: "Database".into(),
            question: "Which database should I use?".into(),
            selected: vec!["SQLite".into()],
            custom: Some("Keep it simple".into()),
        }],
    }
}

#[tokio::test]
async fn finishes_when_model_sends_no_tools() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![final_response("hello there")]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "hi", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "hello there");
    assert_eq!(outcome.tool_calls, 0);
    assert_eq!(session.entries.len(), 2, "user + assistant");
    assert_eq!(ui.text, "hello there");
}

#[tokio::test]
async fn keeps_reasoning_separate_from_the_answer() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![ChatResponse {
        content: "the answer".to_string(),
        reasoning: "private reasoning".to_string(),
        ..ChatResponse::default()
    }]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "think", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "the answer");
    assert_eq!(ui.text, "the answer");
    assert_eq!(ui.reasoning, "private reasoning");

    assert_eq!(session.entries.len(), 3, "user, reasoning, assistant");
    assert!(matches!(
        &session.entries[1].kind,
        hilo::session::EntryKind::Reasoning { .. }
    ));
    match &session.entries[2].kind {
        hilo::session::EntryKind::Assistant { content, .. } => {
            assert_eq!(content, "the answer");
            assert!(!content.contains("private reasoning"));
        }
        other => panic!("expected assistant entry, got {other:?}"),
    }
}

#[tokio::test]
async fn drops_reasoning_that_duplicates_the_visible_answer() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![ChatResponse {
        content: "same answer".to_string(),
        reasoning: "same answer".to_string(),
        finish_reason: Some("stop".to_string()),
        ..ChatResponse::default()
    }]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "think", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "same answer");
    assert_eq!(ui.text, "same answer");
    assert_eq!(ui.reasoning, "");
    assert_eq!(ui.reasoning_discarded, 1);
    assert_eq!(session.entries.len(), 2, "user + assistant only");
    assert!(matches!(
        &session.entries[1].kind,
        hilo::session::EntryKind::Assistant { content, .. } if content == "same answer"
    ));
}

#[tokio::test]
async fn executes_read_tool_then_continues() {
    let (dir, store, mut session) = setup();
    std::fs::write(dir.path().join("hello.txt"), "hi from file\n").unwrap();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(ToolCall {
            id: "call_1".to_string(),
            name: "read".to_string(),
            arguments: json!({ "path": "hello.txt" }),
        }),
        final_response("done"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "read the file", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.tool_calls, 1);
    assert_eq!(session.entries.len(), 4, "user, assistant, tool, assistant");

    let tool_result = session
        .entries
        .iter()
        .find_map(|entry| match &entry.kind {
            hilo::session::EntryKind::ToolResult { content, .. } => Some(content),
            _ => None,
        })
        .expect("tool result entry");
    assert!(tool_result.contains("hi from file"));
}

#[tokio::test]
async fn denied_tool_is_reported_as_error_result() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(bash_call("call_1")),
        final_response("ok"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi {
        decision: ApprovalDecision::Reject,
        ..TestUi::default()
    };

    agent
        .run_turn(&store, &mut session, "run echo", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(ui.approvals.len(), 1);
    let tool_result = session
        .entries
        .iter()
        .find_map(|entry| match &entry.kind {
            hilo::session::EntryKind::ToolResult {
                content, is_error, ..
            } => Some((content.clone(), *is_error)),
            _ => None,
        })
        .expect("tool result entry");
    assert!(tool_result.1);
    assert!(tool_result.0.contains("denied"));
}

#[tokio::test]
async fn denied_bash_command_never_executes() {
    let (dir, store, mut session) = setup();
    let marker = dir.path().join("should-not-exist");
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(ToolCall {
            id: "call_1".to_string(),
            name: "bash".to_string(),
            arguments: json!({
                "command": format!("touch '{}'", marker.display())
            }),
        }),
        final_response("ok"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi {
        decision: ApprovalDecision::Reject,
        ..TestUi::default()
    };

    agent
        .run_turn(&store, &mut session, "run touch", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(ui.approvals.len(), 1);
    assert!(!marker.exists(), "a rejected bash call must not execute");
}

#[tokio::test]
async fn cancellation_kills_a_running_bash_command() {
    let (dir, store, mut session) = setup();
    let marker = dir.path().join("should-not-exist");
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(ToolCall {
            id: "call_1".to_string(),
            name: "bash".to_string(),
            arguments: json!({
                "command": format!("sleep 1; touch '{}'", marker.display())
            }),
        }),
        final_response("unreachable"),
    ]));
    let runtime = RuntimeConfig::default();
    let agent = build_agent_with_permissions(
        provider,
        dir.path(),
        runtime.clone(),
        PermissionConfig {
            auto_approve_shell: true,
            ..PermissionConfig::default()
        },
    );
    let mut ui = TestUi::default();
    let cancellation = Cancellation::new();
    let cancel = cancellation.clone();
    let handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cancel.cancel();
    });

    let error = agent
        .run_turn_with_cancel(
            &store,
            &mut session,
            "run sleep",
            None,
            &mut ui,
            &cancellation,
        )
        .await
        .unwrap_err();
    handle.await.unwrap();
    assert!(matches!(error, HiloError::Cancelled));

    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(
        !marker.exists(),
        "a cancelled bash command and its descendants must stop"
    );
}

#[tokio::test]
async fn ask_user_returns_structured_answers_and_persists_result() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(ask_user_call("call_1")),
        final_response("done"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi {
        question_response: Some(question_response()),
        ..TestUi::default()
    };

    let outcome = agent
        .run_turn(&store, &mut session, "ask me", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.tool_calls, 1);
    assert_eq!(ui.questions.len(), 1);
    assert!(
        ui.approvals.is_empty(),
        "read-only questions do not need approval"
    );
    assert_eq!(ui.results, vec![("ask_user".to_string(), false)]);
    let tool_result = session
        .entries
        .iter()
        .find_map(|entry| match &entry.kind {
            hilo::session::EntryKind::ToolResult {
                tool_name,
                content,
                is_error,
                ..
            } if tool_name == "ask_user" => Some((content.clone(), *is_error)),
            _ => None,
        })
        .expect("ask_user result entry");
    assert!(!tool_result.1);
    assert!(tool_result.0.contains("SQLite"));
    assert!(tool_result.0.contains("Keep it simple"));
}

#[tokio::test]
async fn ask_user_dismissal_is_a_recoverable_error_result() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(ask_user_call("call_1")),
        final_response("continued"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "ask me", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "continued");
    assert_eq!(ui.questions.len(), 1);
    let result = session.entries.iter().find_map(|entry| match &entry.kind {
        hilo::session::EntryKind::ToolResult {
            tool_name,
            content,
            is_error,
            ..
        } if tool_name == "ask_user" => Some((content.clone(), *is_error)),
        _ => None,
    });
    assert!(matches!(result, Some((ref content, true)) if content.contains("dismissed")));
}

#[tokio::test]
async fn ask_user_timeout_closes_the_prompt_and_returns_an_error_result() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(ask_user_call("call_1")),
        final_response("continued"),
    ]));
    let runtime = RuntimeConfig {
        approval_timeout_secs: 0,
        ..RuntimeConfig::default()
    };
    let agent = build_agent(provider, dir.path(), runtime);
    let mut ui = TestUi {
        hang_question: true,
        ..TestUi::default()
    };

    let outcome = agent
        .run_turn(&store, &mut session, "ask me", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "continued");
    assert_eq!(ui.questions.len(), 1);
    assert_eq!(ui.questions_closed.len(), 1);
    let result = session.entries.iter().find_map(|entry| match &entry.kind {
        hilo::session::EntryKind::ToolResult {
            tool_name,
            content,
            is_error,
            ..
        } if tool_name == "ask_user" => Some((content.clone(), *is_error)),
        _ => None,
    });
    assert!(matches!(result, Some((ref content, true)) if content.contains("did not answer")));
}

#[tokio::test]
async fn cancellation_during_question_closes_prompt_and_cancels_turn() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(ask_user_call("call_1")),
        final_response("unreachable"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi {
        hang_question: true,
        ..TestUi::default()
    };
    let cancellation = Cancellation::new();
    let cancel = cancellation.clone();

    let handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
    });

    let error = agent
        .run_turn_with_cancel(&store, &mut session, "ask me", None, &mut ui, &cancellation)
        .await
        .unwrap_err();
    handle.await.unwrap();

    assert!(matches!(error, HiloError::Cancelled));
    assert_eq!(ui.questions_closed.len(), 1);
    assert!(session.entries.iter().any(|entry| matches!(
        &entry.kind,
        hilo::session::EntryKind::ToolResult { content, .. } if content.contains("cancelled")
    )));
}

#[tokio::test]
async fn write_approval_request_includes_a_diff_preview() {
    let (dir, store, mut session) = setup();
    std::fs::write(dir.path().join("notes.txt"), "old line\n").unwrap();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(ToolCall {
            id: "call_1".to_string(),
            name: "write".to_string(),
            arguments: json!({ "path": "notes.txt", "content": "new line\n" }),
        }),
        final_response("done"),
    ]));
    let permissions = PermissionConfig {
        allow_repo_writes: false,
        ..PermissionConfig::default()
    };
    let agent =
        build_agent_with_permissions(provider, dir.path(), RuntimeConfig::default(), permissions);
    let mut ui = TestUi::default();

    agent
        .run_turn(&store, &mut session, "update notes", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(ui.approvals.len(), 1);
    let preview = ui.previews[0].as_deref().expect("write approval preview");
    assert!(preview.contains("-old line"), "{preview}");
    assert!(preview.contains("+new line"), "{preview}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
        "new line\n"
    );
}

#[tokio::test]
async fn always_allow_grants_future_calls_for_the_same_tool_and_risk() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(bash_call("call_1")),
        response_with_tool(bash_call("call_2")),
        final_response("done"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi {
        decision: ApprovalDecision::AlwaysAllow,
        ..TestUi::default()
    };

    agent
        .run_turn(&store, &mut session, "run twice", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(
        ui.approvals.len(),
        1,
        "the second call is covered by the session grant"
    );
    assert_eq!(
        session.entries.len(),
        6,
        "user, 2 assistant, 2 tool, assistant"
    );
}

#[tokio::test]
async fn always_allow_persistent_grants_future_calls_like_session_grants() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(bash_call("call_1")),
        response_with_tool(bash_call("call_2")),
        final_response("done"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi {
        decision: ApprovalDecision::AlwaysAllowPersistent,
        ..TestUi::default()
    };

    agent
        .run_turn(&store, &mut session, "run twice", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(
        ui.approvals.len(),
        1,
        "the second call is covered by the persistent grant"
    );
}

#[tokio::test]
async fn cancellation_during_streaming_returns_cancelled() {
    let (dir, store, mut session) = setup();
    let agent = build_agent(Arc::new(SlowProvider), dir.path(), RuntimeConfig::default());
    let mut ui = TestUi::default();
    let cancellation = Cancellation::new();
    let cancel = cancellation.clone();

    let handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
    });

    let error = agent
        .run_turn_with_cancel(&store, &mut session, "wait", None, &mut ui, &cancellation)
        .await
        .unwrap_err();
    handle.await.unwrap();

    assert!(matches!(error, HiloError::Cancelled));
    assert_eq!(ui.text, "partial");
    assert_eq!(
        session.entries.len(),
        1,
        "only the user entry was persisted"
    );
}

#[tokio::test]
async fn cancellation_while_provider_request_is_pending_returns_cancelled() {
    let (dir, store, mut session) = setup();
    let agent = build_agent(
        Arc::new(PendingRequestProvider),
        dir.path(),
        RuntimeConfig::default(),
    );
    let mut ui = TestUi::default();
    let cancellation = Cancellation::new();
    let cancel = cancellation.clone();

    let handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
    });

    let error = tokio::time::timeout(
        Duration::from_secs(2),
        agent.run_turn_with_cancel(&store, &mut session, "wait", None, &mut ui, &cancellation),
    )
    .await
    .expect("cancellation must interrupt a pending provider request")
    .unwrap_err();
    handle.await.unwrap();

    assert!(matches!(error, HiloError::Cancelled));
}

#[tokio::test]
async fn cancellation_during_approval_closes_the_prompt_and_cancels_the_tool() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(bash_call("call_1")),
        final_response("unreachable"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi {
        hang: true,
        ..TestUi::default()
    };
    let cancellation = Cancellation::new();
    let cancel = cancellation.clone();

    let handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
    });

    let error = agent
        .run_turn_with_cancel(
            &store,
            &mut session,
            "run echo",
            None,
            &mut ui,
            &cancellation,
        )
        .await
        .unwrap_err();
    handle.await.unwrap();

    assert!(matches!(error, HiloError::Cancelled));
    assert_eq!(ui.approvals.len(), 1);
    assert_eq!(ui.closed.len(), 1, "the approval prompt was closed");
    let cancelled = session.entries.iter().any(|entry| {
        matches!(
            &entry.kind,
            hilo::session::EntryKind::ToolResult { content, .. } if content.contains("cancelled")
        )
    });
    assert!(cancelled, "a cancelled tool result keeps the history valid");
}

#[tokio::test]
async fn default_runtime_has_no_iteration_cap() {
    let (dir, store, mut session) = setup();
    let mut responses: Vec<ChatResponse> = (0..25)
        .map(|index| {
            response_with_tool(ToolCall {
                id: format!("call_{index}"),
                name: "read".to_string(),
                arguments: json!({ "path": "missing.txt" }),
            })
        })
        .collect();
    responses.push(final_response("done"));
    let provider = Arc::new(MockProvider::new(responses));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "keep working", None, &mut ui)
        .await
        .unwrap();
    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.tool_calls, 25);
}

#[tokio::test]
async fn stops_at_iteration_limit() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![response_with_tool(ToolCall {
        id: "call_1".to_string(),
        name: "read".to_string(),
        arguments: json!({ "path": "missing.txt" }),
    })]));
    let runtime = RuntimeConfig {
        max_tool_iterations: 1,
        ..RuntimeConfig::default()
    };
    let agent = build_agent(provider, dir.path(), runtime);
    let mut ui = TestUi::default();

    let error = agent
        .run_turn(&store, &mut session, "loop", None, &mut ui)
        .await
        .unwrap_err();
    assert!(matches!(error, HiloError::IterationLimit(1)));
}

/// Records the requests the agent sends, so tests can assert what the model
/// was actually advertised.
struct RecordingProvider {
    requests: Mutex<Vec<ChatRequest>>,
    response: ChatResponse,
}

impl RecordingProvider {
    fn new(response: ChatResponse) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            response,
        }
    }

    fn tools(&self) -> Vec<String> {
        self.requests.lock().unwrap()[0]
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect()
    }
}

#[async_trait]
impl Provider for RecordingProvider {
    fn name(&self) -> &str {
        "mock"
    }

    fn model(&self) -> &str {
        "mock-model"
    }

    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn chat(&self, request: ChatRequest) -> hilo::Result<ChatResponse> {
        self.requests.lock().unwrap().push(request);
        Ok(self.response.clone())
    }

    async fn stream_chat(&self, request: ChatRequest) -> hilo::Result<ProviderStream> {
        self.requests.lock().unwrap().push(request);
        let response = self.response.clone();
        let mut events = Vec::new();
        if !response.content.is_empty() {
            events.push(StreamEvent::Text(response.content.clone()));
        }
        for call in response.tool_calls.clone() {
            events.push(StreamEvent::ToolCall(call));
        }
        events.push(StreamEvent::Done {
            finish_reason: Some("stop".to_string()),
        });
        Ok(Box::pin(stream::iter(
            events.into_iter().map(Ok::<_, HiloError>),
        )))
    }
}

fn execute_call(code: &str) -> ToolCall {
    ToolCall {
        id: "call_exec".to_string(),
        name: "execute".to_string(),
        arguments: json!({ "code": code }),
    }
}

fn code_runtime() -> RuntimeConfig {
    RuntimeConfig {
        tool_mode: ToolMode::Code,
        ..RuntimeConfig::default()
    }
}

#[tokio::test]
async fn direct_mode_advertises_every_tool_and_no_execute() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(RecordingProvider::new(final_response("done")));
    let agent = build_agent(provider.clone(), dir.path(), RuntimeConfig::default());

    agent
        .run_turn(&store, &mut session, "hi", None, &mut TestUi::default())
        .await
        .unwrap();

    let tools = provider.tools();
    assert!(tools.len() > 1, "direct mode advertises the tool list");
    assert!(!tools.contains(&"execute".to_string()));
}

#[tokio::test]
async fn code_mode_advertises_one_documented_execute_tool() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(RecordingProvider::new(final_response("done")));
    let agent = build_agent(provider.clone(), dir.path(), code_runtime());

    agent
        .run_turn(&store, &mut session, "hi", None, &mut TestUi::default())
        .await
        .unwrap();

    assert_eq!(provider.tools(), vec!["execute".to_string()]);
    let request = provider.requests.lock().unwrap()[0].clone();
    let description = &request.tools[0].description;
    assert!(description.contains("read(path)"));
    assert!(description.contains("web_fetch(url)"));
}

#[tokio::test]
async fn code_mode_script_runs_nested_tools_and_persists_one_result() {
    let (dir, store, mut session) = setup();
    std::fs::write(dir.path().join("hello.txt"), "hi from file\n").unwrap();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(execute_call("read(\"hello.txt\")")),
        final_response("done"),
    ]));
    let agent = build_agent(provider, dir.path(), code_runtime());
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "read it", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.tool_calls, 1, "one top-level execute call");

    let results: Vec<_> = session
        .entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            hilo::session::EntryKind::ToolResult {
                tool_name,
                content,
                is_error,
                ..
            } => Some((tool_name.clone(), content.clone(), *is_error)),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 1, "nested calls stay inside the script");
    assert_eq!(results[0].0, "execute");
    assert!(!results[0].2);
    assert!(results[0].1.contains("hi from file"));
    assert_eq!(
        ui.results,
        vec![("read".to_string(), false), ("execute".to_string(), false)],
        "each call reports exactly one result"
    );
    assert_eq!(
        ui.tool_starts,
        vec![
            ("execute".to_string(), ToolScope::root()),
            (
                "read".to_string(),
                ToolScope {
                    parent_id: Some("call_exec".to_string()),
                    depth: 1,
                },
            ),
        ],
        "nested script calls carry the parent execute call and depth"
    );
}

#[tokio::test]
async fn code_mode_nested_calls_go_through_permission() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(execute_call("bash(\"echo hi\")")),
        final_response("ok"),
    ]));
    let agent = build_agent(provider, dir.path(), code_runtime());
    let mut ui = TestUi {
        decision: ApprovalDecision::Reject,
        ..TestUi::default()
    };

    agent
        .run_turn(&store, &mut session, "run echo", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(ui.approvals.len(), 1, "the nested bash call was reviewed");
    let result = session
        .entries
        .iter()
        .find_map(|entry| match &entry.kind {
            hilo::session::EntryKind::ToolResult {
                content, is_error, ..
            } => Some((content.clone(), *is_error)),
            _ => None,
        })
        .expect("execute result");
    assert!(result.1, "a rejected nested call fails the script");
    assert!(result.0.contains("permission denied"));
}

#[tokio::test]
async fn code_mode_nested_ask_user_routes_through_the_ui() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(execute_call(
            "const answer = ask_user({ questions: [{ header: \"Database\", question: \"Which database should I use?\", options: [{ label: \"SQLite\" }, { label: \"PostgreSQL\" }] }] }); return answer;",
        )),
        final_response("done"),
    ]));
    let agent = build_agent(provider, dir.path(), code_runtime());
    let mut ui = TestUi {
        question_response: Some(question_response()),
        ..TestUi::default()
    };

    let outcome = agent
        .run_turn(&store, &mut session, "ask from code mode", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.tool_calls, 1, "one top-level execute call");
    assert_eq!(ui.questions.len(), 1);
    assert!(ui.questions[0].id.starts_with("question_"));
    let results: Vec<_> = session
        .entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            hilo::session::EntryKind::ToolResult {
                tool_name,
                content,
                is_error,
                ..
            } => Some((tool_name.clone(), content.clone(), *is_error)),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 1, "nested calls stay inside the script");
    assert_eq!(results[0].0, "execute");
    assert!(!results[0].2);
    assert!(results[0].1.contains("SQLite"), "{}", results[0].1);
}

#[tokio::test]
async fn code_mode_script_observes_cancellation() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(execute_call("let i = 0; while (true) { i += 1; }")),
        final_response("unreachable"),
    ]));
    let agent = build_agent(provider, dir.path(), code_runtime());
    let mut ui = TestUi::default();
    let cancellation = Cancellation::new();
    let cancel = cancellation.clone();

    let handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    });

    let error = agent
        .run_turn_with_cancel(&store, &mut session, "spin", None, &mut ui, &cancellation)
        .await
        .unwrap_err();
    handle.await.unwrap();

    assert!(matches!(error, HiloError::Cancelled));
    let cancelled = session.entries.iter().any(|entry| {
        matches!(
            &entry.kind,
            hilo::session::EntryKind::ToolResult { content, .. } if content.contains("cancelled")
        )
    });
    assert!(cancelled, "the execute call is recorded as cancelled");
}

#[tokio::test]
async fn compact_appends_a_summary_note_and_skips_redundant_runs() {
    let (dir, store, mut session) = setup();
    store
        .append(
            &mut session,
            hilo::session::EntryKind::User {
                content: "old question".into(),
            },
        )
        .unwrap();
    store
        .append(
            &mut session,
            hilo::session::EntryKind::Assistant {
                content: "old answer".into(),
                tool_calls: Vec::new(),
            },
        )
        .unwrap();

    let provider = Arc::new(RecordingProvider::new(final_response("concise summary")));
    let agent = build_agent(provider.clone(), dir.path(), RuntimeConfig::default());

    let outcome = agent
        .compact(&store, &mut session, Some("focus on tests"))
        .await
        .unwrap();
    assert_eq!(outcome.summary, "concise summary");
    assert_eq!(outcome.entries_summarized, 2);
    assert_eq!(session.entries.len(), 3);
    assert!(matches!(
        &session.entries[2].kind,
        hilo::session::EntryKind::Note { content } if content == "concise summary"
    ));

    {
        let requests = provider.requests.lock().unwrap();
        let request = &requests[0];
        assert!(request.messages[0].content.contains("focus on tests"));
        assert!(request.tools.is_empty());
        assert!(
            request
                .messages
                .iter()
                .any(|message| message.content == "old question")
        );
        assert!(
            request
                .messages
                .iter()
                .any(|message| message.content == "old answer")
        );
    }

    let error = agent.compact(&store, &mut session, None).await.unwrap_err();
    assert!(matches!(error, HiloError::Session(message) if message.contains("nothing new")));
    assert_eq!(
        session.entries.len(),
        3,
        "a no-op compaction appends nothing"
    );

    let persisted = store.load(&session.meta.id).unwrap();
    assert_eq!(persisted.entries.len(), 3);
    assert!(matches!(
        &persisted.entries[2].kind,
        hilo::session::EntryKind::Note { content } if content == "concise summary"
    ));
}

#[tokio::test]
async fn compact_rejects_an_empty_summary_without_appending() {
    let (dir, store, mut session) = setup();
    store
        .append(
            &mut session,
            hilo::session::EntryKind::User {
                content: "question".into(),
            },
        )
        .unwrap();
    let provider = Arc::new(RecordingProvider::new(final_response("   ")));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());

    let error = agent.compact(&store, &mut session, None).await.unwrap_err();
    assert!(matches!(error, HiloError::Provider(message) if message.contains("empty summary")));
    assert_eq!(session.entries.len(), 1);
}

#[tokio::test]
async fn compact_retries_with_a_larger_budget_when_the_first_summary_is_empty() {
    let (dir, store, mut session) = setup();
    store
        .append(
            &mut session,
            hilo::session::EntryKind::User {
                content: "question".into(),
            },
        )
        .unwrap();
    // A reasoning model can spend the default output budget on thinking and
    // return an empty, length-truncated summary. The retry with a larger
    // budget must succeed and carry that budget on the request.
    let provider = Arc::new(MockProvider::new(vec![
        ChatResponse {
            content: String::new(),
            finish_reason: Some("length".to_string()),
            ..ChatResponse::default()
        },
        final_response("the real summary"),
    ]));
    let agent = build_agent(provider.clone(), dir.path(), RuntimeConfig::default());

    let outcome = agent.compact(&store, &mut session, None).await.unwrap();
    assert_eq!(outcome.summary, "the real summary");
    assert_eq!(session.entries.len(), 2, "the summary note is appended");

    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2, "one truncated attempt plus one retry");
    assert_eq!(
        requests[0].max_tokens, None,
        "first attempt uses the default"
    );
    assert_eq!(
        requests[1].max_tokens,
        Some(RuntimeConfig::default().compaction_max_tokens),
        "retry uses the larger compaction budget"
    );
}

#[tokio::test]
async fn auto_compaction_triggers_at_ninety_percent_between_tool_rounds() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        with_usage(response_with_tool(bash_call("call_1")), 90_000, 1_000),
        ChatResponse {
            content: "earlier work".into(),
            usage: TokenUsage {
                input_tokens: Some(80_000),
                output_tokens: Some(2_000),
            },
            ..ChatResponse::default()
        },
        with_usage(final_response("done"), 10_000, 1_000),
    ]));
    let agent = build_agent(provider.clone(), dir.path(), RuntimeConfig::default())
        .with_context_window(Some(100_000));
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "run it", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "done");
    assert_eq!(ui.compactions.len(), 1);
    assert_eq!(ui.compactions[0].summary, "earlier work");
    assert_eq!(ui.compaction_failures.len(), 0);
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 3, "two streamed rounds plus one summary");
    assert!(
        requests[1].tools.is_empty(),
        "compaction advertises no tools"
    );
    drop(requests);
    assert!(
        session.entries.iter().any(|entry| matches!(
            &entry.kind,
            hilo::session::EntryKind::Note { content } if content == "earlier work"
        )),
        "summary is appended as an append-only note"
    );
    assert_eq!(session.meta.last_context_tokens, Some(11_000));
}

#[tokio::test]
async fn auto_compaction_waits_below_ninety_percent() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        with_usage(response_with_tool(bash_call("call_1")), 89_000, 999),
        final_response("done"),
    ]));
    let agent = build_agent(provider.clone(), dir.path(), RuntimeConfig::default())
        .with_context_window(Some(100_000));
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "run it", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "done");
    assert!(ui.compactions.is_empty());
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
    assert!(
        !session
            .entries
            .iter()
            .any(|entry| matches!(entry.kind, hilo::session::EntryKind::Note { .. }))
    );
}

#[tokio::test]
async fn auto_compaction_uses_persisted_context_usage_before_first_request() {
    let (dir, store, mut session) = setup();
    session.meta.last_context_tokens = Some(95_000);
    store.save_meta(&mut session.meta).unwrap();
    let provider = Arc::new(MockProvider::new(vec![
        ChatResponse {
            content: "summary from prior turn".into(),
            usage: TokenUsage {
                input_tokens: Some(50_000),
                output_tokens: Some(1_000),
            },
            ..ChatResponse::default()
        },
        final_response("done"),
    ]));
    let agent = build_agent(provider.clone(), dir.path(), RuntimeConfig::default())
        .with_context_window(Some(100_000));
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "continue", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "done");
    assert_eq!(ui.compactions.len(), 1);
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].tools.is_empty());
    drop(requests);
    assert_eq!(session.meta.last_context_tokens, None);
}

#[tokio::test]
async fn auto_compaction_failure_keeps_the_turn_running() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![
        with_usage(final_response("done"), 95_000, 1_000),
        // The first compaction attempt and the larger-budget retry both come
        // back empty, so compaction fails and the turn must still finish.
        ChatResponse {
            content: String::new(),
            ..ChatResponse::default()
        },
        ChatResponse {
            content: String::new(),
            ..ChatResponse::default()
        },
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default())
        .with_context_window(Some(100_000));
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "finish", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "done");
    assert_eq!(ui.compactions.len(), 0);
    assert_eq!(ui.compaction_failures.len(), 1);
}

#[tokio::test]
async fn cancelling_a_running_tool_returns_a_result_and_continues_the_turn() {
    let (dir, store, mut session) = setup();
    let marker = dir.path().join("should-not-exist");
    let provider = Arc::new(MockProvider::new(vec![
        response_with_tool(ToolCall {
            id: "call_1".to_string(),
            name: "bash".to_string(),
            arguments: json!({
                "command": format!("sleep 1; touch '{}'", marker.display())
            }),
        }),
        final_response("the command was cancelled"),
    ]));
    let agent = build_agent_with_permissions(
        Arc::clone(&provider) as Arc<dyn Provider>,
        dir.path(),
        RuntimeConfig::default(),
        PermissionConfig {
            auto_approve_shell: true,
            ..PermissionConfig::default()
        },
    );
    let mut ui = TestUi::default();
    let cancellation = Cancellation::new();
    let cancel = cancellation.clone();
    let handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cancel.cancel_tool();
    });

    let outcome = agent
        .run_turn_with_cancel(
            &store,
            &mut session,
            "run sleep",
            None,
            &mut ui,
            &cancellation,
        )
        .await
        .unwrap();
    handle.await.unwrap();

    assert_eq!(outcome.text, "the command was cancelled");
    assert_eq!(outcome.tool_calls, 1);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(
        !marker.exists(),
        "a cancelled bash command and its descendants must stop"
    );

    let results: Vec<(String, bool)> = session
        .entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            hilo::session::EntryKind::ToolResult {
                tool_name,
                content,
                is_error,
                ..
            } => Some((format!("{tool_name}: {content}"), *is_error)),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 1);
    assert!(results[0].1);
    assert!(results[0].0.contains("bash: tool call cancelled by user"));

    let requests = provider.requests.lock().unwrap();
    assert_eq!(
        requests.len(),
        2,
        "the model gets another request after cancel"
    );
    let tool_message = requests[1]
        .messages
        .iter()
        .find(|message| message.role == hilo::provider::Role::Tool)
        .expect("the cancelled tool result is sent back to the model");
    assert!(tool_message.content.contains("tool call cancelled by user"));
}

#[tokio::test]
async fn retried_attempt_discards_partial_output_before_streaming_the_next() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(RetryingPartialProvider {
        attempts: std::sync::atomic::AtomicUsize::new(0),
    });
    let runtime = RuntimeConfig {
        provider_retry_delay_ms: 0,
        ..RuntimeConfig::default()
    };
    let agent = build_agent(provider.clone(), dir.path(), runtime);
    let mut ui = TestUi::default();

    let outcome = agent
        .run_turn(&store, &mut session, "hi", None, &mut ui)
        .await
        .unwrap();

    assert_eq!(outcome.text, "fresh answer");
    assert_eq!(ui.text, "fresh answer", "stale partial text was discarded");
    assert_eq!(
        ui.reasoning, "fresh reasoning",
        "stale reasoning was discarded"
    );
    assert_eq!(ui.discarded, 1);
    assert_eq!(
        provider.attempts.load(std::sync::atomic::Ordering::SeqCst),
        2
    );
    assert_eq!(
        session.entries.len(),
        3,
        "only the accepted attempt is persisted"
    );
}

#[tokio::test]
async fn content_filter_finish_reason_fails_fast_without_retrying() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(ContentFilterProvider {
        attempts: std::sync::atomic::AtomicUsize::new(0),
    });
    let runtime = RuntimeConfig {
        provider_retry_delay_ms: 0,
        ..RuntimeConfig::default()
    };
    let agent = build_agent(provider.clone(), dir.path(), runtime);
    let mut ui = TestUi::default();

    let error = agent
        .run_turn(&store, &mut session, "hi", None, &mut ui)
        .await
        .unwrap_err();

    assert!(
        error.to_string().contains("content filtered or refused"),
        "unexpected error: {error}"
    );
    assert_eq!(
        provider.attempts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "content_filter is not retried"
    );
    assert_eq!(ui.text, "", "filtered partial output is discarded");
    assert_eq!(ui.discarded, 1);
}

#[tokio::test]
async fn empty_stream_without_finish_reason_is_retried_then_rejected() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(EmptyStreamProvider {
        attempts: std::sync::atomic::AtomicUsize::new(0),
    });
    let runtime = RuntimeConfig {
        provider_retry_delay_ms: 0,
        ..RuntimeConfig::default()
    };
    let agent = build_agent(provider.clone(), dir.path(), runtime);
    let mut ui = TestUi::default();

    let error = agent
        .run_turn(&store, &mut session, "hi", None, &mut ui)
        .await
        .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("stream ended without a finish reason"),
        "unexpected error: {error}"
    );
    assert_eq!(
        provider.attempts.load(std::sync::atomic::Ordering::SeqCst),
        4,
        "one initial attempt plus three retries"
    );
    assert_eq!(ui.discarded, 4);
}

#[tokio::test]
async fn compaction_retry_budget_never_shrinks_below_the_endpoint_default() {
    let (dir, store, mut session) = setup();
    store
        .append(
            &mut session,
            hilo::session::EntryKind::User {
                content: "question".into(),
            },
        )
        .unwrap();
    let provider = Arc::new(LargeDefaultCompactionProvider {
        requests: Mutex::new(Vec::new()),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let runtime = RuntimeConfig {
        compaction_max_tokens: 8_192,
        provider_retry_delay_ms: 0,
        ..RuntimeConfig::default()
    };
    let agent = build_agent(provider.clone(), dir.path(), runtime);

    let outcome = agent.compact(&store, &mut session, None).await.unwrap();
    assert_eq!(outcome.summary, "budgeted summary");
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].max_tokens, None);
    assert_eq!(
        requests[1].max_tokens,
        Some(32_768),
        "retry uses the endpoint default because it exceeds compaction_max_tokens"
    );
}
