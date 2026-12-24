use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::json;

use hilo::{
    config::RuntimeConfig,
    tools::{
        Risk, Tool, ToolContext,
        subagent::SubagentTool,
        types::{SubagentRequest, SubagentRunner},
    },
};

#[derive(Debug)]
struct MockRunner {
    requests: Mutex<Vec<SubagentRequest>>,
    active: AtomicUsize,
    max_active: AtomicUsize,
    delay: Duration,
}

impl MockRunner {
    fn with_delay(delay: Duration) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            delay,
        }
    }
}

#[async_trait]
impl SubagentRunner for MockRunner {
    async fn run(&self, request: SubagentRequest) -> Result<String, String> {
        self.requests.lock().unwrap().push(request.clone());
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(format!("done: {}", request.prompt))
    }
}

fn context(runner: Arc<MockRunner>) -> ToolContext {
    let dir = tempfile::tempdir().unwrap();
    ToolContext::new(
        dir.path().canonicalize().unwrap(),
        &RuntimeConfig::default(),
    )
    .with_subagent_runner(runner)
}

#[tokio::test]
async fn subagent_tool_runs_batch_tasks_concurrently_with_model_overrides() {
    let runner = Arc::new(MockRunner::with_delay(Duration::from_millis(40)));
    let ctx = context(Arc::clone(&runner));
    let tool = SubagentTool;

    let outcome = tool
        .execute(
            &ctx,
            json!({
                "tasks": [
                    { "prompt": "alpha", "endpoint": "fast", "model": "m-small" },
                    { "prompt": "beta", "model": "m-large" }
                ]
            }),
        )
        .await;

    assert!(!outcome.is_error, "{}", outcome.content);
    assert!(
        outcome.content.contains("done: alpha"),
        "{}",
        outcome.content
    );
    assert!(
        outcome.content.contains("done: beta"),
        "{}",
        outcome.content
    );
    assert!(
        runner.max_active.load(Ordering::SeqCst) >= 2,
        "batch tasks should run concurrently"
    );
    let requests = runner.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().any(|request| {
        request.prompt == "alpha"
            && request.endpoint.as_deref() == Some("fast")
            && request.model.as_deref() == Some("m-small")
    }));
    assert!(requests.iter().any(|request| {
        request.prompt == "beta"
            && request.endpoint.is_none()
            && request.model.as_deref() == Some("m-large")
    }));
}

#[tokio::test]
async fn subagent_tool_forwards_single_prompt_model_and_classifies_risk() {
    let runner = Arc::new(MockRunner::with_delay(Duration::ZERO));
    let ctx = context(Arc::clone(&runner));
    let tool = SubagentTool;

    assert_eq!(tool.risk(&json!({ "prompt": "inspect" })), Risk::ReadOnly);
    assert_eq!(
        tool.risk(&json!({ "prompt": "edit", "read_only": false })),
        Risk::Shell
    );
    assert_eq!(
        tool.risk(&json!({
            "tasks": [
                { "prompt": "inspect" },
                { "prompt": "edit", "read_only": false }
            ]
        })),
        Risk::Shell
    );

    let outcome = tool
        .execute(
            &ctx,
            json!({ "prompt": "single", "endpoint": "remote", "model": "qwen-x" }),
        )
        .await;
    assert!(!outcome.is_error, "{}", outcome.content);
    assert_eq!(outcome.content, "done: single");
    let requests = runner.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].endpoint.as_deref(), Some("remote"));
    assert_eq!(requests[0].model.as_deref(), Some("qwen-x"));
}
