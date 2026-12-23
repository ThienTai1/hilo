//! Per-turn file checkpoints for `/undo`.
//!
//! Before `write` or `edit` modifies a repository file during a turn, the
//! original bytes (or the fact that the file did not exist) are recorded in a
//! checkpoint directory under the session storage root. When the turn ends a
//! manifest is written; `/undo` restores the most recent checkpoint and
//! removes it so repeated calls walk backwards through turns.
//!
//! Checkpoints are intentionally outside the repository working tree and the
//! session log stays append-only: undoing a turn only restores files.

use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{HiloError, Result};

const MANIFEST_FILE: &str = "manifest.json";
const BLOB_DIR: &str = "blobs";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointManifest {
    id: String,
    created_at: DateTime<Utc>,
    files: Vec<CheckpointFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointFile {
    /// Repository-relative path using `/` separators.
    path: String,
    existed: bool,
    /// Blob filename under `blobs/` when `existed` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snapshot: Option<String>,
    /// Unix permission bits captured with the snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<u32>,
}

#[derive(Debug)]
struct ActiveTurn {
    files: Vec<CheckpointFile>,
    seen: HashSet<PathBuf>,
}

/// Records the original contents of files changed during one turn.
///
/// Tool contexts receive an `Arc<CheckpointRecorder>`; `write` and `edit`
/// call [`CheckpointRecorder::record`] immediately before modifying a file.
#[derive(Debug)]
pub struct CheckpointRecorder {
    /// Directory for this turn's manifest and blobs.
    checkpoint_dir: PathBuf,
    project_dir: PathBuf,
    active: Mutex<Option<ActiveTurn>>,
}

/// Files restored or removed by a successful undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoOutcome {
    pub checkpoint_id: String,
    pub created_at: DateTime<Utc>,
    /// Repository-relative paths restored to their prior contents.
    pub restored: Vec<String>,
    /// Repository-relative paths that did not exist before the turn and were
    /// removed.
    pub removed: Vec<String>,
}

impl UndoOutcome {
    /// One-line summary for status bars and transcripts.
    pub fn summary(&self) -> String {
        match (self.restored.len(), self.removed.len()) {
            (0, 0) => "undid previous turn (no files changed)".into(),
            (restored, 0) => format!("undid previous turn: restored {restored} file(s)"),
            (0, removed) => format!("undid previous turn: removed {removed} newly created file(s)"),
            (restored, removed) => format!(
                "undid previous turn: restored {restored} file(s) and removed {removed} newly created file(s)"
            ),
        }
    }
}

impl CheckpointRecorder {
    /// Start a fresh checkpoint for one turn. `session_checkpoint_root` is the
    /// per-session directory (it can be shared across turns).
    pub fn new(session_checkpoint_root: PathBuf, project_dir: PathBuf) -> Self {
        let project_dir = project_dir.canonicalize().unwrap_or(project_dir);
        let checkpoint_dir =
            session_checkpoint_root.join(uuid::Uuid::new_v4().simple().to_string());
        Self {
            checkpoint_dir,
            project_dir,
            active: Mutex::new(Some(ActiveTurn {
                files: Vec::new(),
                seen: HashSet::new(),
            })),
        }
    }

    /// Snapshot `path` before its first modification in this turn. Paths
    /// outside the project root or repeated paths are handled safely.
    pub fn record(&self, path: &Path) -> Result<()> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(active) = guard.as_mut() else {
            return Ok(());
        };
        let canonical_parent = path.parent().and_then(|parent| parent.canonicalize().ok());
        let normalized = match canonical_parent {
            Some(parent) if path.exists() => path
                .canonicalize()
                .unwrap_or_else(|_| parent.join(path.file_name().unwrap_or_default())),
            Some(parent) => parent.join(path.file_name().unwrap_or_default()),
            None => path.to_path_buf(),
        };
        let relative = normalized
            .strip_prefix(&self.project_dir)
            .map_err(|_| {
                HiloError::Checkpoint(format!(
                    "refusing to checkpoint path outside the project: {}",
                    path.display()
                ))
            })?
            .to_path_buf();
        if active.seen.contains(&relative) {
            return Ok(());
        }

        let mut file = CheckpointFile {
            path: relative.to_string_lossy().replace('\\', "/"),
            existed: false,
            snapshot: None,
            mode: None,
        };
        if normalized.exists() {
            if !normalized.is_file() {
                return Err(HiloError::Checkpoint(format!(
                    "refusing to checkpoint non-file path: {}",
                    path.display()
                )));
            }
            let bytes = fs::read(&normalized).map_err(|error| {
                HiloError::Checkpoint(format!(
                    "cannot read '{}' for checkpoint: {error}",
                    path.display()
                ))
            })?;
            let blob_name = format!("{:04}.bin", active.files.len());
            let blob_dir = self.checkpoint_dir.join(BLOB_DIR);
            fs::create_dir_all(&blob_dir).map_err(|error| {
                HiloError::Checkpoint(format!(
                    "cannot create checkpoint directory '{}': {error}",
                    blob_dir.display()
                ))
            })?;
            fs::write(blob_dir.join(&blob_name), &bytes).map_err(|error| {
                HiloError::Checkpoint(format!(
                    "cannot write checkpoint blob '{}': {error}",
                    blob_name
                ))
            })?;
            file.existed = true;
            file.snapshot = Some(blob_name);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.mode = fs::metadata(&normalized)
                    .ok()
                    .map(|metadata| metadata.permissions().mode() & 0o777);
            }
        }
        active.seen.insert(relative);
        active.files.push(file);
        Ok(())
    }

    /// Commit the checkpoint for this turn. Turns that recorded no file
    /// changes leave nothing behind. Returns the number of recorded files.
    pub fn finish(&self) -> Result<usize> {
        let active = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let Some(active) = active else {
            return Ok(0);
        };
        if active.files.is_empty() {
            let _ = fs::remove_dir_all(&self.checkpoint_dir);
            return Ok(0);
        }
        let manifest = CheckpointManifest {
            id: self
                .checkpoint_dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            created_at: Utc::now(),
            files: active.files,
        };
        fs::create_dir_all(&self.checkpoint_dir).map_err(|error| {
            HiloError::Checkpoint(format!(
                "cannot create checkpoint directory '{}': {error}",
                self.checkpoint_dir.display()
            ))
        })?;
        let raw = serde_json::to_string_pretty(&manifest)?;
        let tmp = self.checkpoint_dir.join(format!("{MANIFEST_FILE}.tmp"));
        fs::write(&tmp, raw).map_err(|error| {
            HiloError::Checkpoint(format!("cannot write checkpoint manifest: {error}"))
        })?;
        fs::rename(&tmp, self.checkpoint_dir.join(MANIFEST_FILE)).map_err(|error| {
            HiloError::Checkpoint(format!("cannot finalize checkpoint manifest: {error}"))
        })?;
        Ok(manifest.files.len())
    }
}

/// Restore the most recent checkpoint for a session and delete it.
pub fn undo_last(session_checkpoint_root: &Path, project_dir: &Path) -> Result<UndoOutcome> {
    let project_dir = project_dir
        .canonicalize()
        .unwrap_or_else(|_| project_dir.to_path_buf());
    let mut checkpoints = Vec::new();
    if session_checkpoint_root.is_dir() {
        for entry in fs::read_dir(session_checkpoint_root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let manifest_path = entry.path().join(MANIFEST_FILE);
            let raw = match fs::read_to_string(&manifest_path) {
                Ok(raw) => raw,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    tracing::warn!(
                        path = %manifest_path.display(),
                        %error,
                        "skipping unreadable checkpoint manifest"
                    );
                    continue;
                }
            };
            match serde_json::from_str::<CheckpointManifest>(&raw) {
                Ok(manifest) => checkpoints.push((manifest, entry.path())),
                Err(error) => {
                    tracing::warn!(
                        path = %manifest_path.display(),
                        %error,
                        "skipping invalid checkpoint manifest"
                    );
                }
            }
        }
    }
    checkpoints.sort_by(|left, right| {
        (left.0.created_at, &left.0.id).cmp(&(right.0.created_at, &right.0.id))
    });
    let (manifest, checkpoint_dir) = checkpoints.pop().ok_or_else(|| {
        HiloError::Checkpoint("no checkpoint available to undo in this session".into())
    })?;

    let mut restored = Vec::new();
    let mut removed = Vec::new();
    for file in &manifest.files {
        let relative = safe_relative_path(&file.path)?;
        let target = restore_path(&project_dir, &relative)?;
        if file.existed {
            let snapshot = file.snapshot.as_deref().ok_or_else(|| {
                HiloError::Checkpoint(format!(
                    "checkpoint is missing a snapshot for '{}'",
                    file.path
                ))
            })?;
            let blob_path = checkpoint_dir.join(BLOB_DIR).join(snapshot);
            let bytes = fs::read(&blob_path).map_err(|error| {
                HiloError::Checkpoint(format!(
                    "cannot read checkpoint snapshot '{}': {error}",
                    blob_path.display()
                ))
            })?;
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            if target.is_dir() {
                return Err(HiloError::Checkpoint(format!(
                    "cannot restore '{}': path is now a directory",
                    file.path
                )));
            }
            fs::write(&target, bytes)?;
            #[cfg(unix)]
            if let Some(mode) = file.mode {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&target, fs::Permissions::from_mode(mode))?;
            }
            restored.push(file.path.clone());
        } else {
            match fs::remove_file(&target) {
                Ok(()) => removed.push(file.path.clone()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    removed.push(file.path.clone())
                }
                Err(error) => {
                    return Err(HiloError::Checkpoint(format!(
                        "cannot remove '{}' created during the undone turn: {error}",
                        file.path
                    )));
                }
            }
            prune_empty_parents(target.parent(), &project_dir);
        }
    }

    fs::remove_dir_all(&checkpoint_dir).map_err(|error| {
        HiloError::Checkpoint(format!(
            "restored files but could not remove checkpoint '{}': {error}",
            checkpoint_dir.display()
        ))
    })?;

    Ok(UndoOutcome {
        checkpoint_id: manifest.id,
        created_at: manifest.created_at,
        restored,
        removed,
    })
}

fn safe_relative_path(raw: &str) -> Result<PathBuf> {
    let path = Path::new(raw);
    if raw.trim().is_empty() || path.is_absolute() {
        return Err(HiloError::Checkpoint(format!(
            "checkpoint contains unsafe path '{raw}'"
        )));
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(HiloError::Checkpoint(format!(
                    "checkpoint contains unsafe path '{raw}'"
                )));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(HiloError::Checkpoint(format!(
            "checkpoint contains unsafe path '{raw}'"
        )));
    }
    Ok(clean)
}

/// Resolve a checkpoint target and ensure it (or its nearest existing
/// ancestor) stays inside the project after following symlinks.
fn restore_path(project_dir: &Path, relative: &Path) -> Result<PathBuf> {
    let target = project_dir.join(relative);
    if target.symlink_metadata().is_ok() {
        let canonical = target.canonicalize().map_err(|error| {
            HiloError::Checkpoint(format!(
                "cannot resolve restore target '{}': {error}",
                target.display()
            ))
        })?;
        if !canonical.starts_with(project_dir) {
            return Err(HiloError::Checkpoint(format!(
                "refusing to restore path outside the project: {}",
                relative.display()
            )));
        }
        return Ok(target);
    }
    let mut ancestor = target.parent();
    while let Some(dir) = ancestor {
        if dir.exists() {
            let canonical = dir.canonicalize().map_err(|error| {
                HiloError::Checkpoint(format!(
                    "cannot resolve restore directory '{}': {error}",
                    dir.display()
                ))
            })?;
            if !canonical.starts_with(project_dir) {
                return Err(HiloError::Checkpoint(format!(
                    "refusing to restore path outside the project: {}",
                    relative.display()
                )));
            }
            break;
        }
        ancestor = dir.parent();
    }
    Ok(target)
}

/// Remove empty directories left behind after deleting a newly created file,
/// stopping at the project root.
fn prune_empty_parents(mut dir: Option<&Path>, project_dir: &Path) {
    while let Some(current) = dir {
        if current == project_dir || !current.starts_with(project_dir) {
            break;
        }
        if fs::remove_dir(current).is_err() {
            break;
        }
        dir = current.parent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RuntimeConfig;
    use crate::tools::types::{Tool, ToolContext};

    fn root_for(dir: &Path) -> PathBuf {
        dir.join(".checkpoints")
    }

    #[test]
    fn records_once_per_path_and_restores_modified_and_created_files() {
        let project = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let existing = project.path().join("src/main.rs");
        fs::create_dir_all(existing.parent().unwrap()).unwrap();
        fs::write(&existing, "before\n").unwrap();
        let created = project.path().join("src/new.rs");
        let checkpoint_root = root_for(store.path());
        let recorder = CheckpointRecorder::new(checkpoint_root.clone(), project.path().into());

        recorder.record(&existing).unwrap();
        fs::write(&existing, "during\n").unwrap();
        // A second change in the same turn keeps the first snapshot.
        recorder.record(&existing).unwrap();
        fs::write(&existing, "after\n").unwrap();
        recorder.record(&created).unwrap();
        fs::write(&created, "brand new\n").unwrap();
        assert_eq!(recorder.finish().unwrap(), 2);

        let outcome = undo_last(&checkpoint_root, project.path()).unwrap();
        assert_eq!(outcome.restored, vec!["src/main.rs"]);
        assert_eq!(outcome.removed, vec!["src/new.rs"]);
        assert_eq!(fs::read_to_string(&existing).unwrap(), "before\n");
        assert!(!created.exists());
        assert!(outcome.summary().contains("restored 1 file(s)"));
        assert!(undo_last(&checkpoint_root, project.path()).is_err());
    }

    #[test]
    fn empty_turn_does_not_leave_a_checkpoint() {
        let store = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let checkpoint_root = root_for(store.path());
        let recorder = CheckpointRecorder::new(checkpoint_root.clone(), project.path().into());
        assert_eq!(recorder.finish().unwrap(), 0);
        assert!(!checkpoint_root.exists());
        assert!(undo_last(&checkpoint_root, project.path()).is_err());
    }

    #[test]
    fn undo_walks_back_through_turns_newest_first() {
        let project = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let file = project.path().join("notes.txt");
        fs::write(&file, "v0").unwrap();
        let checkpoint_root = root_for(store.path());

        let first = CheckpointRecorder::new(checkpoint_root.clone(), project.path().into());
        first.record(&file).unwrap();
        fs::write(&file, "v1").unwrap();
        first.finish().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = CheckpointRecorder::new(checkpoint_root.clone(), project.path().into());
        second.record(&file).unwrap();
        fs::write(&file, "v2").unwrap();
        second.finish().unwrap();

        undo_last(&checkpoint_root, project.path()).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "v1");
        undo_last(&checkpoint_root, project.path()).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "v0");
        assert!(undo_last(&checkpoint_root, project.path()).is_err());
    }

    #[test]
    fn rejects_checkpoint_paths_that_escape_the_project() {
        let project = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let outside = project.path().parent().unwrap().join("outside-hilo.txt");
        let recorder = CheckpointRecorder::new(root_for(store.path()), project.path().into());
        let error = recorder.record(&outside).unwrap_err();
        assert!(error.to_string().contains("outside the project"));
    }

    #[test]
    fn rejects_manifests_with_unsafe_paths_without_touching_files() {
        let project = tempfile::tempdir().unwrap();
        let checkpoint_root = root_for(project.path());
        let checkpoint_dir = checkpoint_root.join("evil");
        fs::create_dir_all(&checkpoint_dir).unwrap();
        let manifest = CheckpointManifest {
            id: "evil".into(),
            created_at: Utc::now(),
            files: vec![CheckpointFile {
                path: "../escape.txt".into(),
                existed: false,
                snapshot: None,
                mode: None,
            }],
        };
        fs::write(
            checkpoint_dir.join(MANIFEST_FILE),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();
        let error = undo_last(&checkpoint_root, project.path()).unwrap_err();
        assert!(error.to_string().contains("unsafe path"));
    }

    #[tokio::test]
    async fn write_and_edit_tools_checkpoint_before_changing_files() {
        let project = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let existing = project.path().join("src/lib.rs");
        fs::create_dir_all(existing.parent().unwrap()).unwrap();
        fs::write(&existing, "fn a() {}\n").unwrap();
        let checkpoint_root = root_for(store.path());
        let recorder = std::sync::Arc::new(CheckpointRecorder::new(
            checkpoint_root.clone(),
            project.path().into(),
        ));
        let ctx = ToolContext::new(project.path().into(), &RuntimeConfig::default())
            .with_checkpoint(std::sync::Arc::clone(&recorder));

        let written = crate::tools::write::WriteTool
            .execute(
                &ctx,
                serde_json::json!({
                    "path": "src/lib.rs",
                    "content": "fn b() {}\n"
                }),
            )
            .await;
        assert!(!written.is_error, "{}", written.content);
        let edited = crate::tools::edit::EditTool
            .execute(
                &ctx,
                serde_json::json!({
                    "path": "src/lib.rs",
                    "old_string": "fn b()",
                    "new_string": "fn c()"
                }),
            )
            .await;
        assert!(!edited.is_error, "{}", edited.content);
        recorder.finish().unwrap();
        assert_eq!(fs::read_to_string(&existing).unwrap(), "fn c() {}\n");

        undo_last(&checkpoint_root, project.path()).unwrap();
        assert_eq!(fs::read_to_string(&existing).unwrap(), "fn a() {}\n");
    }
}
