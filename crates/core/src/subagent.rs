//! Background subagent task tracking shared by presentation clients.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crate::agent::Cancellation;

/// Lifecycle state of a background subagent task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentTaskStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl SubagentTaskStatus {
    pub fn label(self) -> &'static str {
        match self {
            SubagentTaskStatus::Running => "running",
            SubagentTaskStatus::Completed => "completed",
            SubagentTaskStatus::Failed => "failed",
            SubagentTaskStatus::Cancelled => "cancelled",
        }
    }

    pub fn is_running(self) -> bool {
        matches!(self, SubagentTaskStatus::Running)
    }
}

/// Presentation-neutral snapshot of one background subagent task.
#[derive(Debug, Clone)]
pub struct SubagentTaskSummary {
    pub id: String,
    pub prompt: String,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub status: SubagentTaskStatus,
    pub elapsed: Duration,
    pub output: Option<String>,
    pub error: Option<String>,
}

struct SubagentTaskRecord {
    id: String,
    prompt: String,
    endpoint: Option<String>,
    model: Option<String>,
    status: SubagentTaskStatus,
    started_at: Instant,
    finished_at: Option<Instant>,
    output: Option<String>,
    error: Option<String>,
    cancellation: Cancellation,
}

/// Tracks background subagent runs so clients can show `/tasks`, cancel a
/// running task, or clear finished entries. The actual work runs on Tokio
/// tasks owned by `App`; this type only holds shared status.
pub struct SubagentTaskManager {
    tasks: Mutex<Vec<SubagentTaskRecord>>,
    next_id: AtomicU64,
}

impl Default for SubagentTaskManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SubagentTaskManager {
    pub fn new() -> Self {
        Self {
            tasks: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
        }
    }

    /// Register a newly started task and return its id plus cancellation handle.
    pub fn register(
        &self,
        prompt: impl Into<String>,
        endpoint: Option<String>,
        model: Option<String>,
    ) -> (String, Cancellation) {
        let number = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id = format!("task-{number}");
        let cancellation = Cancellation::new();
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.push(SubagentTaskRecord {
                id: id.clone(),
                prompt: prompt.into(),
                endpoint,
                model,
                status: SubagentTaskStatus::Running,
                started_at: Instant::now(),
                finished_at: None,
                output: None,
                error: None,
                cancellation: cancellation.clone(),
            });
        }
        (id, cancellation)
    }

    /// Mark a task finished with its output or error.
    pub fn finish(&self, id: &str, result: Result<String, String>, cancelled: bool) {
        let Ok(mut tasks) = self.tasks.lock() else {
            return;
        };
        let Some(task) = tasks.iter_mut().find(|task| task.id == id) else {
            return;
        };
        task.finished_at = Some(Instant::now());
        match result {
            _ if cancelled => {
                task.status = SubagentTaskStatus::Cancelled;
            }
            Ok(output) => {
                task.status = SubagentTaskStatus::Completed;
                task.output = Some(output);
            }
            Err(error) => {
                task.status = SubagentTaskStatus::Failed;
                task.error = Some(error);
            }
        }
    }

    /// Snapshot of all tasks in insertion order.
    pub fn snapshot(&self) -> Vec<SubagentTaskSummary> {
        let Ok(tasks) = self.tasks.lock() else {
            return Vec::new();
        };
        tasks
            .iter()
            .map(|task| {
                let elapsed = task
                    .finished_at
                    .unwrap_or_else(Instant::now)
                    .saturating_duration_since(task.started_at);
                SubagentTaskSummary {
                    id: task.id.clone(),
                    prompt: task.prompt.clone(),
                    endpoint: task.endpoint.clone(),
                    model: task.model.clone(),
                    status: task.status,
                    elapsed,
                    output: task.output.clone(),
                    error: task.error.clone(),
                }
            })
            .collect()
    }

    /// Request cancellation of a running task. Returns whether it was running.
    pub fn cancel(&self, id: &str) -> bool {
        let Ok(tasks) = self.tasks.lock() else {
            return false;
        };
        let Some(task) = tasks
            .iter()
            .find(|task| task.id == id && task.status.is_running())
        else {
            return false;
        };
        task.cancellation.cancel();
        true
    }

    /// Remove all tasks that are no longer running. Returns the number removed.
    pub fn clear_finished(&self) -> usize {
        let Ok(mut tasks) = self.tasks.lock() else {
            return 0;
        };
        let before = tasks.len();
        tasks.retain(|task| task.status.is_running());
        before - tasks.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_track_status_cancel_and_clear() {
        let manager = SubagentTaskManager::new();
        let (first, cancel_first) = manager.register("scan repo", Some("local".into()), None);
        let (second, _) = manager.register("summarize", None, Some("fast".into()));

        let snapshot = manager.snapshot();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0].id, first);
        assert_eq!(snapshot[0].status, SubagentTaskStatus::Running);
        assert_eq!(snapshot[1].model.as_deref(), Some("fast"));

        manager.finish(&first, Ok("found 3 files".into()), false);
        let snapshot = manager.snapshot();
        assert_eq!(snapshot[0].status, SubagentTaskStatus::Completed);
        assert_eq!(snapshot[0].output.as_deref(), Some("found 3 files"));

        assert!(manager.cancel(&second));
        assert!(!cancel_first.is_cancelled());
        assert!(!manager.cancel("missing"));
        manager.finish(&second, Err("aborted".into()), true);
        let snapshot = manager.snapshot();
        assert_eq!(snapshot[1].status, SubagentTaskStatus::Cancelled);
        assert_eq!(snapshot[1].error, None);

        assert_eq!(manager.clear_finished(), 2);
        assert!(manager.snapshot().is_empty());
    }
}
