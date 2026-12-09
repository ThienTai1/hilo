use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::stream;
use serde_json::json;

use hilo::{
    agent::{Agent, AgentUi},
    config::{Config, RuntimeConfig},
    context::ContextBuilder,
    error::HiloError,
    permission::{ApprovalRequest, PermissionLayer},
    provider::{
        ChatRequest, ChatResponse, Provider, ProviderStream, StreamEvent, TokenUsage, ToolCall,
    },
    session::{Session, SessionStore},
    tools::{ToolContext, ToolOutcome, default_registry},
};

struct MockProvider {
    responses: Mutex<VecDeque<ChatResponse>>,
}

impl MockProvider {
    fn new(responses: Vec<ChatResponse>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
        }
    }

    fn next(&self) -> ChatResponse {
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("mock provider ran out of responses")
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

    async fn chat(&self, _request: ChatRequest) -> hilo::Result<ChatResponse> {
        Ok(self.next())
    }

    async fn stream_chat(&self, _request: ChatRequest) -> hilo::Result<ProviderStream> {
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
        events.push(StreamEvent::Done);
        Ok(Box::pin(stream::iter(
            events.into_iter().map(Ok::<_, HiloError>),
        )))
    }
}

#[derive(Default)]
struct TestUi {
    text: String,
    reasoning: String,
    approvals: Vec<String>,
    deny: bool,
}

#[async_trait]
impl AgentUi for TestUi {
    fn on_reasoning(&mut self, text: &str) {
        self.reasoning.push_str(text);
    }

    fn on_text(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn on_tool_start(&mut self, _call: &ToolCall) {}

    fn on_tool_result(&mut self, _call: &ToolCall, _outcome: &ToolOutcome) {}

    async fn approve(&mut self, request: &ApprovalRequest) -> bool {
        self.approvals.push(request.summary.clone());
        !self.deny
    }
}

fn build_agent(provider: Arc<dyn Provider>, project: &Path, runtime: RuntimeConfig) -> Agent {
    let config = Config {
        runtime: runtime.clone(),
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
        response_with_tool(ToolCall {
            id: "call_1".to_string(),
            name: "bash".to_string(),
            arguments: json!({ "command": "echo hi" }),
        }),
        final_response("ok"),
    ]));
    let agent = build_agent(provider, dir.path(), RuntimeConfig::default());
    let mut ui = TestUi {
        deny: true,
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
async fn stops_at_iteration_limit() {
    let (dir, store, mut session) = setup();
    let provider = Arc::new(MockProvider::new(vec![response_with_tool(ToolCall {
        id: "call_1".to_string(),
        name: "ls".to_string(),
        arguments: json!({}),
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
