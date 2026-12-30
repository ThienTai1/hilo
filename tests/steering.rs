use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::stream;
use serde_json::json;

use hilo::{
    agent::{Agent, AgentUi, Cancellation, Steering, ToolScope},
    config::{Config, PermissionConfig, RuntimeConfig},
    context::ContextBuilder,
    error::HiloError,
    permission::{ApprovalDecision, ApprovalRequest, PermissionLayer},
    provider::{ChatRequest, ChatResponse, Provider, ProviderStream, Role, StreamEvent, ToolCall},
    session::{EntryKind, Session, SessionStore},
    tools::{ToolContext, ToolOutcome, default_registry},
};

/// Returns scripted responses and optionally pushes a steering message while
/// streaming the first request, which mirrors a user typing mid-response.
struct SteeringProvider {
    responses: Mutex<VecDeque<ChatResponse>>,
    requests: Mutex<Vec<ChatRequest>>,
    steering: Option<Steering>,
    steer_on_request: Option<usize>,
    steer_message: Option<String>,
}

impl SteeringProvider {
    fn new(responses: Vec<ChatResponse>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
            steering: None,
            steer_on_request: None,
            steer_message: None,
        }
    }

    fn steer(mut self, steering: Steering, request: usize, message: &str) -> Self {
        self.steering = Some(steering);
        self.steer_on_request = Some(request);
        self.steer_message = Some(message.to_string());
        self
    }
}

#[async_trait]
impl Provider for SteeringProvider {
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

    async fn stream_chat(&self, request: ChatRequest) -> hilo::Result<ProviderStream> {
        let request_index = {
            let mut requests = self.requests.lock().unwrap();
            let index = requests.len() + 1;
            requests.push(request);
            index
        };
        if self.steer_on_request == Some(request_index)
            && let (Some(steering), Some(message)) = (&self.steering, &self.steer_message)
        {
            steering.push(message.clone());
        }
        let response = self.responses.lock().unwrap().pop_front().unwrap();
        let mut events = Vec::new();
        if !response.content.is_empty() {
            events.push(StreamEvent::Text(response.content));
        }
        for call in response.tool_calls {
            events.push(StreamEvent::ToolCall(call));
        }
        events.push(StreamEvent::Usage(response.usage));
        events.push(StreamEvent::Done {
            finish_reason: response.finish_reason.or_else(|| Some("stop".into())),
        });
        Ok(Box::pin(stream::iter(
            events.into_iter().map(Ok::<_, HiloError>),
        )))
    }
}

#[derive(Default)]
struct RecordingUi {
    text: String,
    steered: Vec<String>,
}

#[async_trait]
impl AgentUi for RecordingUi {
    fn on_text(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn on_steering(&mut self, text: &str) {
        self.steered.push(text.to_string());
    }

    fn on_tool_start(&mut self, _call: &ToolCall, _scope: ToolScope) {}

    fn on_tool_result(&mut self, _call: &ToolCall, _outcome: &ToolOutcome, _scope: ToolScope) {}

    async fn approve(&mut self, _request: &ApprovalRequest) -> ApprovalDecision {
        ApprovalDecision::Reject
    }
}

fn setup() -> (tempfile::TempDir, SessionStore, Session) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let session = store.create(project, "mock", "mock-model").unwrap();
    (dir, store, session)
}

fn agent(provider: Arc<dyn Provider>, project: &Path) -> Agent {
    let runtime = RuntimeConfig::default();
    let config = Config {
        runtime,
        permissions: PermissionConfig::default(),
        ..Config::default()
    };
    Agent::new(
        provider,
        Arc::new(default_registry()),
        PermissionLayer::new(config.permissions.clone()),
        ContextBuilder::new(),
        config.runtime.clone(),
        ToolContext::new(project.to_path_buf(), &config.runtime),
    )
}

fn read_call(id: &str, path: &str) -> ToolCall {
    ToolCall {
        id: id.to_string(),
        name: "read".to_string(),
        arguments: json!({ "path": path }),
    }
}

fn tool_response(calls: Vec<ToolCall>) -> ChatResponse {
    ChatResponse {
        tool_calls: calls,
        finish_reason: Some("tool_calls".into()),
        ..ChatResponse::default()
    }
}

fn final_response(text: &str) -> ChatResponse {
    ChatResponse {
        content: text.to_string(),
        finish_reason: Some("stop".into()),
        ..ChatResponse::default()
    }
}

#[tokio::test]
async fn steering_interrupts_the_active_stream_and_reaches_the_model_immediately() {
    let (dir, store, mut session) = setup();
    let steering = Steering::new();
    let provider = Arc::new(
        SteeringProvider::new(vec![
            tool_response(vec![
                read_call("call_1", "missing-a.txt"),
                read_call("call_2", "missing-b.txt"),
            ]),
            final_response("stopped both and checked c"),
        ])
        .steer(steering.clone(), 1, "actually check c instead"),
    );
    let agent = agent(provider.clone(), dir.path());
    let mut ui = RecordingUi::default();

    let outcome = agent
        .run_turn_with_steering(
            &store,
            &mut session,
            "start",
            None,
            &mut ui,
            &Cancellation::new(),
            &steering,
        )
        .await
        .unwrap();

    assert_eq!(outcome.text, "stopped both and checked c");
    assert_eq!(
        outcome.tool_calls, 0,
        "the interrupted request's tool calls never ran"
    );
    assert_eq!(ui.steered, vec!["actually check c instead".to_string()]);

    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let messages = &requests[1].messages;
    let user_messages: Vec<&str> = messages
        .iter()
        .filter(|message| message.role == Role::User)
        .map(|message| message.content.as_str())
        .collect();
    assert_eq!(user_messages, vec!["start", "actually check c instead"]);
    assert!(
        messages.iter().all(|message| message.role != Role::Tool),
        "no partial tool batch is persisted when the stream is interrupted"
    );

    let users: Vec<&str> = session
        .entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            EntryKind::User { content } => Some(content.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(users, vec!["start", "actually check c instead"]);
}

#[tokio::test]
async fn steering_before_any_stream_output_keeps_the_turn_running() {
    let (dir, store, mut session) = setup();
    let steering = Steering::new();
    let provider = Arc::new(
        SteeringProvider::new(vec![
            final_response("first answer"),
            final_response("guided answer"),
        ])
        .steer(steering.clone(), 1, "now mention the caveat"),
    );
    let agent = agent(provider.clone(), dir.path());
    let mut ui = RecordingUi::default();

    let outcome = agent
        .run_turn_with_steering(
            &store,
            &mut session,
            "explain",
            None,
            &mut ui,
            &Cancellation::new(),
            &steering,
        )
        .await
        .unwrap();

    assert_eq!(outcome.text, "guided answer");
    assert_eq!(ui.steered, vec!["now mention the caveat".to_string()]);
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let last_request = &requests[1].messages;
    assert!(
        last_request.iter().any(
            |message| message.role == Role::User && message.content == "now mention the caveat"
        )
    );
    let roles: Vec<Role> = session
        .entries
        .iter()
        .map(|entry| match entry.kind {
            EntryKind::User { .. } => Role::User,
            EntryKind::Assistant { .. } => Role::Assistant,
            _ => Role::Tool,
        })
        .collect();
    assert_eq!(roles, vec![Role::User, Role::User, Role::Assistant]);
}

struct SteeringToolUi {
    steering: Steering,
    pushed: bool,
    steered: Vec<String>,
}

#[async_trait]
impl AgentUi for SteeringToolUi {
    fn on_text(&mut self, _text: &str) {}

    fn on_steering(&mut self, text: &str) {
        self.steered.push(text.to_string());
    }

    fn on_tool_start(&mut self, _call: &ToolCall, _scope: ToolScope) {
        if !self.pushed {
            self.pushed = true;
            self.steering.push("actually check c instead");
        }
    }

    fn on_tool_result(&mut self, _call: &ToolCall, _outcome: &ToolOutcome, _scope: ToolScope) {}

    async fn approve(&mut self, _request: &ApprovalRequest) -> ApprovalDecision {
        ApprovalDecision::Reject
    }
}

#[tokio::test]
async fn steering_during_tools_cancels_remaining_calls_and_preserves_pairs() {
    let (dir, store, mut session) = setup();
    let steering = Steering::new();
    let provider = Arc::new(SteeringProvider::new(vec![
        tool_response(vec![
            read_call("call_1", "missing-a.txt"),
            read_call("call_2", "missing-b.txt"),
        ]),
        final_response("checked c instead"),
    ]));
    let agent = agent(provider.clone(), dir.path());
    let mut ui = SteeringToolUi {
        steering: steering.clone(),
        pushed: false,
        steered: Vec::new(),
    };

    let outcome = agent
        .run_turn_with_steering(
            &store,
            &mut session,
            "start",
            None,
            &mut ui,
            &Cancellation::new(),
            &steering,
        )
        .await
        .unwrap();

    assert_eq!(outcome.text, "checked c instead");
    assert_eq!(outcome.tool_calls, 2);
    assert_eq!(ui.steered, vec!["actually check c instead".to_string()]);

    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let messages = &requests[1].messages;
    let tool_messages: Vec<&str> = messages
        .iter()
        .filter(|message| message.role == Role::Tool)
        .filter_map(|message| message.tool_call_id.as_deref())
        .collect();
    assert_eq!(
        tool_messages,
        vec!["call_1", "call_2"],
        "every assistant tool call keeps a matching result"
    );
    let steering_position = messages
        .iter()
        .position(|message| message.role == Role::User && message.content.contains("actually"))
        .unwrap();
    let last_tool_position = messages
        .iter()
        .rposition(|message| message.role == Role::Tool)
        .unwrap();
    assert!(
        steering_position > last_tool_position,
        "the new user message follows the cancelled tool batch"
    );

    let cancelled = session
        .entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            EntryKind::ToolResult {
                tool_call_id,
                content,
                ..
            } if tool_call_id == "call_2" => Some(content.as_str()),
            _ => None,
        })
        .next()
        .expect("cancelled tool result persisted");
    assert!(cancelled.contains("cancel"));
}

#[tokio::test]
async fn follow_up_without_steering_still_finishes_normally() {
    let (dir, store, mut session) = setup();
    let steering = Steering::new();
    let provider = Arc::new(SteeringProvider::new(vec![final_response("done")]));
    let agent = agent(provider.clone(), dir.path());
    let mut ui = RecordingUi::default();

    let outcome = agent
        .run_turn_with_steering(
            &store,
            &mut session,
            "single request",
            None,
            &mut ui,
            &Cancellation::new(),
            &steering,
        )
        .await
        .unwrap();

    assert_eq!(outcome.text, "done");
    assert!(ui.steered.is_empty());
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
}
