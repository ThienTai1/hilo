//! Live smoke tests for the macOS desktop backend.
//!
//! Ignored by default because they read real windows and require the terminal
//! (or app) running the test to have Accessibility and Screen Recording
//! permissions. Run with:
//! ```text
//! cargo test -p hilo-desktop --test live_desktop -- --ignored --nocapture
//! ```

#![cfg(target_os = "macos")]

use hilo_desktop::{DesktopBackend, MacDesktop, ObserveOptions};

#[tokio::test]
#[ignore = "reads real desktop windows and requires macOS permissions"]
async fn live_desktop_permissions_windows_observe_and_screenshot() {
    let backend = MacDesktop::new();
    let permissions = backend.permissions().await.expect("permissions check");
    println!("permissions: {permissions:?}");

    let windows = backend.list_windows().await.expect("window list");
    println!("on-screen windows: {}", windows.len());
    for window in windows.iter().take(20) {
        println!(
            "  #{} {} — {} pid={} bounds=({:.0},{:.0}) {:.0}x{:.0}",
            window.id,
            window.app,
            window.title,
            window.pid,
            window.bounds.x,
            window.bounds.y,
            window.bounds.width,
            window.bounds.height
        );
    }
    assert!(
        !windows.is_empty(),
        "expected at least one on-screen window"
    );

    if permissions.accessibility {
        let target = windows
            .iter()
            .find(|window| !window.title.trim().is_empty())
            .expect("a titled window to observe");
        match backend.observe(target.id, ObserveOptions::default()).await {
            Ok(observation) => {
                println!(
                    "observed #{}: {} text chars, {} interactive elements",
                    target.id,
                    observation.text.chars().count(),
                    observation.elements.len()
                );
                for element in observation.elements.iter().take(15) {
                    println!("  {}", format_element(element));
                }
                assert!(!observation.elements.is_empty());
            }
            Err(error) => {
                println!("observe failed for window #{}: {error}", target.id);
                panic!("accessibility snapshot failed: {error}");
            }
        }
    } else {
        println!("skipping observe: Accessibility permission is not granted");
    }

    if permissions.screen_recording {
        let target = &windows[0];
        let bytes = backend
            .screenshot(target.id)
            .await
            .expect("window screenshot");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        println!("captured window #{}: {} PNG bytes", target.id, bytes.len());
    } else {
        println!("skipping screenshot: Screen Recording permission is not granted");
    }
}

fn format_element(element: &hilo_desktop::Element) -> String {
    format!(
        "#{} <{}> label={:?} value={:?} bounds={:?} actions={:?}",
        element.index, element.role, element.label, element.value, element.bounds, element.actions
    )
}
