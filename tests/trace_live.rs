use hilo::trace;
use serde_json::json;

#[tokio::test]
async fn live_subscription_receives_scoped_and_redacted_events() {
    // The live bus is process-global for this test binary.
    let mut subscription = trace::subscribe();
    assert!(trace::enabled(), "a live subscriber should enable tracing");
    assert_eq!(trace::subscriber_count(), 1);

    trace::scope(
        trace::TraceContext::new("session-live", "turn-live"),
        async {
            trace::event(
                "live.test",
                json!({ "token": "Bearer super-secret", "note": "sk-secret123" }),
            );
        },
    )
    .await;

    let record = tokio::time::timeout(std::time::Duration::from_secs(2), subscription.recv())
        .await
        .expect("timed out waiting for live trace event")
        .expect("live trace channel closed");

    assert_eq!(record.event, "live.test");
    assert_eq!(record.level, "info");
    assert_eq!(record.fields["session"], "session-live");
    assert_eq!(record.fields["turn"], "turn-live");
    let token = record.fields["token"].as_str().unwrap();
    assert!(!token.contains("super-secret"), "{token}");
    assert!(token.contains("[REDACTED]"));
    assert!(record.formatted().contains("live.test"));

    drop(subscription);
    assert_eq!(trace::subscriber_count(), 0);
}
