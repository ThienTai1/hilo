//! Shared helpers for the model picker test modules.

use super::*;
use hilo_core::{app::EndpointSummary, session::SessionMeta};
use std::path::PathBuf;

pub(super) fn state() -> TuiState {
    let session = Session::new(SessionMeta::new(PathBuf::from("/repo"), "local", "qwen"));
    let mut state = TuiState::from_session(&session);
    state.configure(
        vec![
            EndpointSummary {
                name: "local".into(),
                provider: "ollama".into(),
                model: "qwen2.5".into(),
                thinking: false,
                context_window: None,
                pricing: None,
            },
            EndpointSummary {
                name: "cloud".into(),
                provider: "openai".into(),
                model: "gpt-4o-mini".into(),
                thinking: false,
                context_window: None,
                pricing: Some(hilo_core::config::TokenPricing {
                    input_per_million: 0.15,
                    output_per_million: 0.60,
                }),
            },
        ],
        state.settings.values.clone(),
    );
    state.models = vec!["qwen2.5".into(), "llama3".into()];
    state
}

pub(super) fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}
