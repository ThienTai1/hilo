//! Synchronous host-call bridge used by the interpreter thread.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc::RecvTimeoutError,
    },
    time::{Duration, Instant},
};

use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

use super::HostCall;

/// The script-side bridge to the caller. Every call blocks the interpreter
/// thread and waits for the caller to approve and run the tool.
#[derive(Clone)]
pub(super) struct Bridge {
    pub(super) sender: UnboundedSender<HostCall>,
    pub(super) calls: Arc<AtomicUsize>,
    pub(super) blocked_ms: Arc<AtomicU64>,
    pub(super) max_calls: usize,
    pub(super) reply_timeout: Duration,
}

impl Bridge {
    pub(super) fn call(&self, name: &str, arguments: Value) -> Result<String, String> {
        let issued = self.calls.fetch_add(1, Ordering::Relaxed);
        if issued >= self.max_calls {
            return Err(format!(
                "script exceeded its budget of {} tool calls",
                self.max_calls
            ));
        }

        let (reply, response) = std::sync::mpsc::channel();
        if self
            .sender
            .send(HostCall {
                name: name.to_string(),
                arguments,
                reply,
            })
            .is_err()
        {
            return Err("the agent stopped accepting tool calls".to_string());
        }

        let started = Instant::now();
        let result = response.recv_timeout(self.reply_timeout);
        self.blocked_ms
            .fetch_add(started.elapsed().as_millis() as u64, Ordering::Relaxed);

        match result {
            Ok(reply) if reply.is_error => Err(reply.content),
            Ok(reply) => Ok(reply.content),
            Err(RecvTimeoutError::Timeout) => Err(format!(
                "tool '{name}' did not answer within {} seconds",
                self.reply_timeout.as_secs()
            )),
            Err(RecvTimeoutError::Disconnected) => Err(format!("tool '{name}' was cancelled")),
        }
    }
}
