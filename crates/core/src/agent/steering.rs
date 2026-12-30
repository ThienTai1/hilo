use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use tokio::sync::watch;

/// A cloneable inbox for user messages submitted while a turn is running.
///
/// Messages are immediate: the agent races this inbox against the active
/// model stream and tool execution, abandons that work when a message arrives,
/// appends the user message to the conversation, and sends a new model request
/// right away instead of waiting for the current task to finish.
#[derive(Debug, Clone)]
pub struct Steering {
    queue: Arc<Mutex<VecDeque<String>>>,
    /// Monotonic notification so async waiters can wake without lost wakeups.
    epoch: Arc<watch::Sender<u64>>,
}

impl Default for Steering {
    fn default() -> Self {
        let (epoch, _receiver) = watch::channel(0);
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            epoch: Arc::new(epoch),
        }
    }
}

impl Steering {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue one immediate steering message for the active turn.
    pub fn push(&self, message: impl Into<String>) {
        let message = message.into();
        if message.trim().is_empty() {
            return;
        }
        self.lock().push_back(message);
        self.epoch
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
    }

    /// Take the oldest steering message, if any.
    pub fn pop(&self) -> Option<String> {
        self.lock().pop_front()
    }

    /// Take every pending steering message in submission order.
    pub fn drain(&self) -> Vec<String> {
        self.lock().drain(..).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    /// Resolve as soon as at least one steering message is waiting. Safe to
    /// race against streaming and tool work in `tokio::select!`.
    pub async fn wait_nonempty(&self) {
        let mut rx = self.epoch.subscribe();
        loop {
            if !self.is_empty() {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<String>> {
        self.queue.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_fifo_order_and_ignores_empty_messages() {
        let steering = Steering::new();
        steering.push("first");
        steering.push("   ");
        steering.push("second");
        assert_eq!(steering.len(), 2);
        assert_eq!(steering.pop().as_deref(), Some("first"));
        assert_eq!(steering.pop().as_deref(), Some("second"));
        assert!(steering.pop().is_none());
    }

    #[test]
    fn clones_share_the_same_inbox() {
        let sender = Steering::new();
        let receiver = sender.clone();
        sender.push("redirect");
        assert_eq!(receiver.pop().as_deref(), Some("redirect"));
        assert!(sender.is_empty());
    }

    #[tokio::test]
    async fn waiter_wakes_when_a_message_arrives() {
        let steering = Steering::new();
        let sender = steering.clone();
        let task = tokio::spawn(async move {
            sender.push("interrupt");
        });
        steering.wait_nonempty().await;
        task.await.unwrap();
        assert_eq!(steering.pop().as_deref(), Some("interrupt"));
    }
}
