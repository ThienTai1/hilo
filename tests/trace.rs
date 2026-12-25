use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream;
use hilo::{
    agent::{Agent, Cancellation, NonInteractiveUi},
    config::{PermissionConfig, RuntimeConfig},
    permission::PermissionLayer,
    provider::{ChatRequest, ChatResponse, Provider, ProviderStream, StreamEvent, TokenUsage},
    session::SessionStore,
    tools::{ToolContext, default_registry},
    trace,
};

struct EmptyReasoningProvider;

#[async_trait]
impl Provider for EmptyReasoningProvider {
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
        let events = vec![
            Ok(StreamEvent::Reasoning(
                "thinking with Bearer hidden-token".to_string(),
            )),
            Ok(StreamEvent::Usage(TokenUsage {
                input_tokens: Some(12),
                output_tokens: Some(34),
            })),
            Ok(StreamEvent::Done {
                finish_reason: Some("length".to_string()),
            }),
        ];
        Ok(Box::pin(stream::iter(events)))
    }
}

#[tokio::test]
async fn trace_records_turn_stream_and_redacts_previews() {
    let dir = tempfile::tempdir().unwrap();
    let trace_path = dir.path().join("traces").join("trace.jsonl");
    trace::init(&trace_path, 80).unwrap();

    let project = dir.path().canonicalize().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let mut session = store.create(project.clone(), "mock", "mock-model").unwrap();
    let runtime = RuntimeConfig::default();
    let permissions = PermissionConfig::default();
    let agent = Agent::new(
        Arc::new(EmptyReasoningProvider),
        Arc::new(default_registry()),
        PermissionLayer::new(permissions.clone()),
        hilo::context::ContextBuilder::new(),
        runtime.clone(),
        ToolContext::new(project, &runtime),
    );
    let mut ui = NonInteractiveUi::default();
    agent
        .run_turn_with_cancel(
            &store,
            &mut session,
            "use sk-secret123456\nplease",
            None,
            &mut ui,
            &Cancellation::new(),
        )
        .await
        .unwrap();

    let raw = std::fs::read_to_string(&trace_path).unwrap();
    assert!(!raw.contains("sk-secret123456"), "api key leaked: {raw}");
    assert!(!raw.contains("hidden-token"), "bearer token leaked: {raw}");
    for event in [
        "turn.start",
        "assistant.response",
        "assistant.empty",
        "turn.end",
    ] {
        assert!(
            raw.contains(&format!("\"event\":\"{event}\"")),
            "missing {event}: {raw}"
        );
    }
    assert!(raw.contains("\"finish_reason\":\"length\""));
    assert!(raw.contains("\"output_tokens\":34"));
    assert!(raw.contains("[REDACTED]"));
}
