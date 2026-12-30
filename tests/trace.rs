use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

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

/// The trace sink is process-global (`OnceLock`), so integration tests in this
/// binary share one temporary trace file and take turns on it.
static TRACE_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static TRACE_TEST_FILE: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();

async fn lock_trace_test() -> tokio::sync::MutexGuard<'static, ()> {
    TRACE_TEST_LOCK.lock().await
}

fn trace_test_path() -> PathBuf {
    let (_, path) = TRACE_TEST_FILE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("traces").join("trace.jsonl");
        (dir, path)
    });
    path.clone()
}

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
            Ok(StreamEvent::Text("visible answer".to_string())),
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
    let _guard = lock_trace_test().await;
    let trace_path = trace_test_path();
    trace::init(&trace_path, 80).unwrap();
    let dir = tempfile::tempdir().unwrap();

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
        "provider.request",
        "assistant.first_token",
        "assistant.response",
        "turn.end",
    ] {
        assert!(
            raw.contains(&format!("\"event\":\"{event}\"")),
            "missing {event}: {raw}"
        );
    }
    assert!(raw.contains("\"finish_reason\":\"length\""));
    assert!(raw.contains("\"output_tokens\":34"));
    assert!(raw.contains("\"turn\":\"t-"));
    assert!(raw.contains("[REDACTED]"));
}

struct CountingEmptyProvider {
    attempts: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl Provider for CountingEmptyProvider {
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
        let events = vec![
            Ok(StreamEvent::Reasoning("private thinking".to_string())),
            Ok(StreamEvent::Done {
                finish_reason: Some(if attempt == 0 {
                    "error".to_string()
                } else {
                    "length".to_string()
                }),
            }),
        ];
        Ok(Box::pin(stream::iter(events)))
    }
}

#[tokio::test]
async fn trace_rejects_empty_responses_after_bounded_retries() {
    let _guard = lock_trace_test().await;
    let trace_path = trace_test_path();
    trace::init(&trace_path, 80).unwrap();
    let dir = tempfile::tempdir().unwrap();

    let project = dir.path().canonicalize().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let mut session = store.create(project.clone(), "mock", "mock-model").unwrap();
    let runtime = RuntimeConfig {
        provider_retry_delay_ms: 0,
        ..RuntimeConfig::default()
    };
    let permissions = PermissionConfig::default();
    let provider = Arc::new(CountingEmptyProvider {
        attempts: std::sync::atomic::AtomicUsize::new(0),
    });
    let agent = Agent::new(
        provider.clone(),
        Arc::new(default_registry()),
        PermissionLayer::new(permissions),
        hilo::context::ContextBuilder::new(),
        runtime.clone(),
        ToolContext::new(project, &runtime),
    );
    let mut ui = NonInteractiveUi::default();
    let error = agent
        .run_turn_with_cancel(
            &store,
            &mut session,
            "think",
            None,
            &mut ui,
            &Cancellation::new(),
        )
        .await
        .unwrap_err();

    assert!(
        error.to_string().contains("empty response"),
        "unexpected error: {error}"
    );
    assert_eq!(
        provider.attempts.load(std::sync::atomic::Ordering::SeqCst),
        4,
        "one initial attempt plus three retries"
    );
    let raw = std::fs::read_to_string(&trace_path).unwrap();
    let session_marker = format!("\"session\":\"{}\"", session.meta.id);
    let raw = raw
        .lines()
        .filter(|line| line.contains(&session_marker))
        .collect::<Vec<_>>()
        .join("\n");
    for event in [
        "assistant.empty",
        "assistant.response.invalid",
        "provider.retry",
        "provider.retry.exhausted",
        "turn.error",
    ] {
        assert!(
            raw.contains(&format!("\"event\":\"{event}\"")),
            "missing {event}: {raw}"
        );
    }
    assert!(raw.contains("\"retry\":3"));
    assert!(!raw.contains("sk-"));
}
