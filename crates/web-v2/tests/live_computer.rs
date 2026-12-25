//! Live smoke tests for the persistent computer-use path.
//!
//! These are `#[ignore]`d because they launch a real browser and hit the
//! network. Run with:
//! ```text
//! cargo test -p hilo-web-v2 --test live_computer -- --ignored --nocapture
//! ```

use std::time::Duration;

use hilo_web_v2::{ComputerAction, ComputerBackend, Config, KeyModifier, WebComputerV2};

fn config() -> Config {
    Config {
        chrome_path: std::env::var("HILO_WEB_V2_CHROME_PATH").ok(),
        headless: true,
        no_sandbox: std::env::var("HILO_WEB_V2_NO_SANDBOX").is_ok(),
        timeout: Duration::from_secs(45),
        launch_timeout: Duration::from_secs(20),
        ..Default::default()
    }
}

#[tokio::test]
#[ignore = "launches a real browser and requires network"]
async fn live_computer_use_snapshot_and_screenshot() {
    let backend = WebComputerV2::new(config());
    let page = backend
        .execute(ComputerAction::Navigate {
            url: "https://example.com/".into(),
        })
        .await
        .expect("navigation should succeed");
    assert!(page.url.starts_with("https://example.com"));
    assert!(page.title.contains("Example"));

    let snapshot = backend
        .execute(ComputerAction::Snapshot { max_chars: 4000 })
        .await
        .expect("snapshot should succeed")
        .snapshot
        .expect("snapshot payload");
    println!("snapshot title: {} text: {}", snapshot.title, snapshot.text);
    assert!(snapshot.title.contains("Example"));
    assert!(!snapshot.text.trim().is_empty());
    assert!(!snapshot.elements.is_empty());

    backend
        .execute(ComputerAction::Resize {
            width: 1024,
            height: 768,
        })
        .await
        .expect("resize should succeed");
    let shot = backend
        .execute(ComputerAction::Screenshot)
        .await
        .expect("screenshot should succeed");
    let data = shot.screenshot_base64.expect("screenshot data");
    assert!(data.len() > 100);
    assert_eq!((shot.viewport_width, shot.viewport_height), (1024, 768));

    // Exercise pointer, keyboard, and scroll input against a real page.
    backend
        .execute(ComputerAction::Move { x: 10.0, y: 10.0 })
        .await
        .unwrap();
    backend
        .execute(ComputerAction::Click {
            x: 10.0,
            y: 10.0,
            button: hilo_web_v2::MouseButton::Left,
            clicks: 1,
        })
        .await
        .unwrap();
    backend
        .execute(ComputerAction::Key {
            key: "End".into(),
            modifiers: vec![KeyModifier::Control],
        })
        .await
        .unwrap();
    backend
        .execute(ComputerAction::Scroll {
            x: None,
            y: None,
            delta_x: 0.0,
            delta_y: 200.0,
        })
        .await
        .unwrap();
    backend
        .execute(ComputerAction::Back)
        .await
        .expect("history back should succeed even at the first entry");

    let closed = backend
        .execute(ComputerAction::Close)
        .await
        .expect("close should succeed");
    assert_eq!(closed.notice.as_deref(), Some("Browser session closed."));
}
