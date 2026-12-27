//! Project instruction loading, starter `AGENTS.md`, and pinned-file management.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::error::{HiloError, Result};
use crate::resources::{self, ProjectResources};

use super::App;

impl App {
    /// Snapshot of the project instructions and skills currently in use.
    pub fn resources(&self) -> ProjectResources {
        self.resources
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Rescan instruction files and skills from the project directory.
    /// Existing sessions keep their history; later turns use the fresh set.
    pub fn reload_resources(&self) -> ProjectResources {
        let fresh = resources::load(&self.project_dir);
        *self
            .resources
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = fresh.clone();
        fresh
    }

    /// Create a starter `AGENTS.md` from the current project layout. Refuses
    /// to overwrite an existing file.
    pub fn init_project_instructions(&self) -> Result<PathBuf> {
        let path = self.project_dir.join("AGENTS.md");
        if path.exists() {
            return Err(HiloError::Config(
                "AGENTS.md already exists; edit it and run /reload".into(),
            ));
        }
        let content = resources::generate_initial_agents(&self.project_dir);
        fs::write(&path, content).map_err(|error| {
            HiloError::Config(format!("cannot write '{}': {error}", path.display()))
        })?;
        self.reload_resources();
        Ok(path)
    }

    fn pinned_list_path(&self) -> PathBuf {
        resources::project_config_dir(&self.project_dir).join("pinned")
    }

    fn project_relative_path(&self, raw: &str) -> Result<String> {
        let raw = raw.trim().trim_matches(['"', '\'']);
        if raw.is_empty() {
            return Err(HiloError::Config("file path must not be empty".into()));
        }
        let candidate = if Path::new(raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            self.project_dir.join(raw)
        };
        let canonical = candidate.canonicalize().map_err(|error| {
            HiloError::Config(format!("cannot resolve '{}': {error}", candidate.display()))
        })?;
        if !canonical.starts_with(&self.project_dir) {
            return Err(HiloError::Config(format!(
                "path '{raw}' escapes the repository root"
            )));
        }
        if !canonical.is_file() {
            return Err(HiloError::Config(format!("'{raw}' is not a file")));
        }
        let relative = canonical
            .strip_prefix(&self.project_dir)
            .map_err(|_| HiloError::Config(format!("path '{raw}' escapes the repository root")))?;
        Ok(relative.to_string_lossy().replace('\\', "/"))
    }

    /// Add a repository file to `.hilo/pinned` and reload project instructions
    /// so its contents are included in subsequent turns.
    pub fn pin_project_file(&self, raw: &str) -> Result<String> {
        let relative = self.project_relative_path(raw)?;
        let list = self.pinned_list_path();
        let existing = fs::read_to_string(&list).unwrap_or_default();
        if existing
            .lines()
            .any(|line| line.split('#').next().unwrap_or("").trim() == relative)
        {
            return Ok(format!("{relative} is already pinned"));
        }
        if let Some(parent) = list.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut updated = existing;
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(&relative);
        updated.push('\n');
        fs::write(&list, updated)?;
        self.reload_resources();
        Ok(format!("pinned {relative}"))
    }

    /// Remove a repository file from `.hilo/pinned` and reload instructions.
    pub fn unpin_project_file(&self, raw: &str) -> Result<String> {
        let relative = self.project_relative_path(raw).or_else(|_| {
            let raw = raw.trim().trim_matches(['"', '\'']);
            let normalized = raw.trim_start_matches("./");
            if normalized.is_empty() || normalized.contains("..") {
                return Err(HiloError::Config(format!("invalid pinned path '{raw}'")));
            }
            Ok(normalized.replace('\\', "/"))
        })?;
        let list = self.pinned_list_path();
        let existing = fs::read_to_string(&list).unwrap_or_default();
        let mut kept = Vec::new();
        let mut removed = false;
        for line in existing.lines() {
            let path_part = line.split('#').next().unwrap_or("").trim();
            if path_part == relative {
                removed = true;
                continue;
            }
            kept.push(line);
        }
        if !removed {
            return Ok(format!("{relative} was not pinned"));
        }
        let mut updated = kept.join("\n");
        if !updated.is_empty() {
            updated.push('\n');
        }
        fs::write(&list, updated)?;
        self.reload_resources();
        Ok(format!("unpinned {relative}"))
    }
}
