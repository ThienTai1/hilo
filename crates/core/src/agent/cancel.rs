use tokio::sync::watch;

/// A cooperative, cloneable cancellation signal shared by the TUI and Agent
/// Core. Cancellation is never a panic or an abort: the agent observes it at
/// safe boundaries and returns [`crate::HiloError::Cancelled`].
#[derive(Debug, Clone)]
pub struct Cancellation {
    tx: watch::Sender<bool>,
    /// Monotonic generation for "cancel the current tool" requests. A turn can
    /// keep running after a tool is interrupted, so this is separate from the
    /// turn-abort flag above.
    tool_tx: watch::Sender<u64>,
}

impl Default for Cancellation {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancellation {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        let (tool_tx, _tool_rx) = watch::channel(0);
        Self { tx, tool_tx }
    }

    pub fn cancel(&self) {
        // `send_replace` updates the value even when no receiver is currently
        // subscribed (for example, when cancellation happens before the agent
        // task has started waiting).
        self.tx.send_replace(true);
    }

    /// Ask the tool that is currently running to stop without aborting the
    /// turn. The agent reports a cancelled tool result to the model and then
    /// continues the loop so the model can react.
    pub fn cancel_tool(&self) {
        let next = self.tool_tx.borrow().wrapping_add(1);
        self.tool_tx.send_replace(next);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Generation of the current tool-cancellation request. Capture it before
    /// starting a tool so an earlier cancellation does not affect it.
    pub fn tool_generation(&self) -> u64 {
        *self.tool_tx.borrow()
    }

    /// Resolve when a tool cancellation is requested after `generation`.
    pub async fn tool_cancelled(&self, generation: u64) {
        let mut rx = self.tool_tx.subscribe();
        if *rx.borrow() != generation {
            return;
        }
        while rx.changed().await.is_ok() {
            if *rx.borrow() != generation {
                return;
            }
        }
    }

    /// Resolve as soon as cancellation is requested.
    pub async fn cancelled(&self) {
        let mut rx = self.subscribe();
        if *rx.borrow() {
            return;
        }
        // Sender lives alongside this value; an error only happens when the
        // whole cancellation handle is gone, in which case we also stop.
        let _ = rx.changed().await;
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn observes_cancellation() {
        let cancellation = Cancellation::new();
        assert!(!cancellation.is_cancelled());

        let waiter = cancellation.clone();
        let task = tokio::spawn(async move {
            waiter.cancelled().await;
            waiter.is_cancelled()
        });
        cancellation.cancel();
        assert!(task.await.unwrap());
        assert!(cancellation.is_cancelled());
    }

    #[tokio::test]
    async fn tool_cancellation_is_separate_and_consumable_by_generation() {
        let cancellation = Cancellation::new();
        let before = cancellation.tool_generation();

        // An earlier cancellation must not affect a new tool.
        cancellation.cancel_tool();
        assert!(!cancellation.is_cancelled());
        let current = cancellation.tool_generation();
        assert_ne!(before, current);

        let waiter = cancellation.clone();
        let task = tokio::spawn(async move { waiter.tool_cancelled(current).await });
        cancellation.cancel_tool();
        task.await.unwrap();

        // Turn abort remains fatal and independent.
        cancellation.cancel();
        assert!(cancellation.is_cancelled());
    }
}
