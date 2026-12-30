//! Hilo native GPUI application shell.
//!
//! `crates/gui/app` composes one window with a tab strip; each tab hosts a
//! [`WorkspaceView`] from `hilo-workspace`. Feature crates under
//! `crates/gui/{workspace,search,settings,shared}` never depend on this
//! crate.

pub mod app_view;
pub mod tabs;

pub use app_view::GuiApp;
pub use tabs::{TabId, TabMeta, TabSet};

use std::sync::Arc;

use gpui::{AppContext, Bounds, TaskExt, WindowBounds, WindowOptions, px, size};
use gpui_platform::application;
use hilo_core::app::App;
use hilo_core::error::Result;
use hilo_core::session::Session;

/// Launch the GPUI window for an interactive chat session. Blocks until the
/// window closes.
pub fn run(app: App, session: Session) -> Result<()> {
    // GPUI owns the main thread and its event loop. Reuse the caller's Tokio
    // runtime when launched from async code (such as the CLI); otherwise create
    // one for the lifetime of the window.
    match tokio::runtime::Handle::try_current() {
        Ok(tokio) => launch(app, session, tokio),
        Err(_) => {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            launch(app, session, runtime.handle().clone())
        }
    }
}

fn launch(core: App, session: Session, tokio: tokio::runtime::Handle) -> Result<()> {
    let core = Arc::new(core);
    application()
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
        .run(move |cx| {
            let bounds = Bounds::centered(None, size(px(1120.0), px(740.0)), cx);
            let core = Arc::clone(&core);
            let tokio = tokio.clone();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |window, cx| {
                    let app = cx.new(|cx| {
                        GuiApp::new(Arc::clone(&core), session.clone(), tokio.clone(), cx)
                    });
                    let focus = app.read(cx).active_focus_handle(cx);
                    if let Some(handle) = focus {
                        window.focus(&handle, cx);
                    }
                    app
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
    Ok(())
}

/// Whether a native GUI window can be opened in this environment.
///
/// Returns false when `HILO_NO_GUI` is set, when running over SSH, or when a
/// Linux session has neither `DISPLAY` nor `WAYLAND_DISPLAY`. The CLI falls
/// back to the terminal clients in that case.
pub fn gui_available() -> bool {
    gui_available_for(std::env::consts::OS, |key| std::env::var(key).ok())
}

fn gui_available_for(os: &str, env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |key: &str| env(key).is_some_and(|value| !value.trim().is_empty());
    if set("HILO_NO_GUI") || set("SSH_CONNECTION") || set("SSH_TTY") {
        return false;
    }
    if os == "linux" && !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
        return false;
    }
    matches!(os, "macos" | "linux" | "windows")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let owned: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        move |key| {
            owned
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        }
    }

    #[test]
    fn gui_availability_respects_env_and_display() {
        assert!(gui_available_for("macos", env(&[])));
        assert!(!gui_available_for("macos", env(&[("HILO_NO_GUI", "1")])));
        assert!(!gui_available_for(
            "linux",
            env(&[("SSH_CONNECTION", "1.2.3.4 1234 5.6.7.8 22")])
        ));
        assert!(!gui_available_for("linux", env(&[])));
        assert!(gui_available_for("linux", env(&[("DISPLAY", ":0")])));
        assert!(gui_available_for(
            "linux",
            env(&[("WAYLAND_DISPLAY", "wayland-0")])
        ));
        assert!(gui_available_for("windows", env(&[])));
    }
}
