//! Persisted endpoint/model preferences stored alongside the config file.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::error::HiloError;

use super::App;

/// Small persisted preference record stored next to the config file. It keeps
/// the last endpoint/model chosen by the user so new sessions do not silently
/// fall back to config defaults after a restart.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct AppState {
    #[serde(default)]
    last_endpoint: Option<String>,
    #[serde(default)]
    last_model: Option<String>,
}

impl App {
    /// Update the in-memory preference and persist it for future launches.
    pub(super) fn remember_selection(&self, endpoint: &str, model: &str) {
        *self
            .preferred_endpoint
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = endpoint.to_string();
        *self
            .preferred_model
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(model.to_string());
        save_app_state(
            &self.state_path,
            &AppState {
                last_endpoint: Some(endpoint.to_string()),
                last_model: Some(model.to_string()),
            },
        );
    }
}

pub(super) fn unknown_endpoint_error(config: &Config, name: &str) -> HiloError {
    HiloError::Config(format!(
        "unknown endpoint '{name}'; configured endpoints: {}",
        config
            .endpoints
            .iter()
            .map(|endpoint| endpoint.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// Prefer a saved selection only when its endpoint is still configured.
pub(super) fn remembered_endpoint(
    config: &Config,
    state: &AppState,
) -> Option<(String, Option<String>)> {
    let endpoint = state
        .last_endpoint
        .as_deref()
        .filter(|name| config.endpoint(name).is_some())?;
    let model = state
        .last_model
        .clone()
        .filter(|model| !model.trim().is_empty())
        .or_else(|| {
            config
                .endpoint(endpoint)
                .map(|endpoint| endpoint.model.clone())
        });
    Some((endpoint.to_string(), model))
}

pub(super) fn load_app_state(path: &Path) -> AppState {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|error| {
            tracing::warn!(path = %path.display(), %error, "ignoring unreadable app state");
            AppState::default()
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => AppState::default(),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "could not read app state");
            AppState::default()
        }
    }
}

fn save_app_state(path: &Path, state: &AppState) {
    let result = (|| -> std::result::Result<(), String> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let raw = serde_json::to_string_pretty(state).map_err(|error| error.to_string())?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, raw).map_err(|error| error.to_string())?;
        fs::rename(&tmp, path).map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        tracing::warn!(path = %path.display(), %error, "could not persist last endpoint/model");
    }
}

pub(super) fn expand_tilde(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| path.to_path_buf());
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    path.to_path_buf()
}
