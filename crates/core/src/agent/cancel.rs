use tokio::sync::watch;

/// A cooperative, cloneable cancellation signal shared by the TUI and Agent
/// Core. Cancellation is never a panic or an abort: the agent observes it at
/// safe boundaries and returns [`crate::HiloError::Cancelled`].
#[derive(Debug, Clone)]
pub struct Cancellation {
    tx: watch::Sender<bool>,
}

impl Default for Cancellation {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancellation {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self { tx }
    }

    pub fn cancel(&self) {
        // `send_replace` updates the value even when no receiver is currently
        // subscribed (for example, when cancellation happens before the agent
        // task has started waiting).
        self.tx.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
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
}
