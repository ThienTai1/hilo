//! Blocking QuickJS runtime setup and script execution entry point.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
    time::Instant,
};

use rquickjs::{Context, Runtime};
use tokio::sync::mpsc::UnboundedSender;

use super::bridge::Bridge;
use super::interpreter::run_in_context;
use super::{Cancellation, HostCall, Limits, Output, ProgramError};

/// Run a script to completion. This is blocking: call it from a blocking
/// thread, never on an async worker.
pub fn run(
    code: &str,
    tools: &[&str],
    sender: UnboundedSender<HostCall>,
    limits: Limits,
    cancellation: Arc<dyn Cancellation>,
) -> Result<Output, ProgramError> {
    let script = code.trim();
    if script.is_empty() {
        return Err(ProgramError::failed("the script was empty"));
    }

    let started = Instant::now();
    let blocked_ms = Arc::new(AtomicU64::new(0));
    let bridge = Bridge {
        sender,
        calls: Arc::new(AtomicUsize::new(0)),
        blocked_ms: Arc::clone(&blocked_ms),
        max_calls: limits.max_tool_calls,
        reply_timeout: limits.reply_timeout,
    };

    let runtime = Runtime::new().map_err(|error| {
        ProgramError::failed(format!("failed to start script runtime: {error}"))
    })?;
    runtime.set_memory_limit(limits.max_memory_bytes.max(1024 * 1024));
    runtime.set_max_stack_size(512 * 1024);
    {
        let cancellation = Arc::clone(&cancellation);
        let blocked_ms = Arc::clone(&blocked_ms);
        let timeout = limits.timeout;
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if cancellation.is_cancelled() {
                return true;
            }
            let blocked = Duration::from_millis(blocked_ms.load(Ordering::Relaxed));
            started.elapsed().saturating_sub(blocked) > timeout
        })));
    }

    let context = Context::full(&runtime).map_err(|error| {
        ProgramError::failed(format!("failed to create script context: {error}"))
    })?;
    let result = context.with(|ctx| {
        run_in_context(
            &ctx,
            script,
            tools,
            &bridge,
            &limits,
            &cancellation,
            started,
            &blocked_ms,
        )
    });

    // Dropping the context releases every JS value before the runtime does.
    drop(context);
    drop(runtime);
    result
}
