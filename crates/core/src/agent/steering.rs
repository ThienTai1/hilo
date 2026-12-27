use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

/// A cloneable inbox for steering messages submitted while a turn is running.
///
/// The agent drains messages at safe boundaries (after the current assistant
/// response and all of its tool calls) and injects them as user messages
/// before the next model request. Follow-up messages that should wait for the
/// turn to finish stay in the caller's own queue.
#[derive(Debug, Clone, Default)]
pub struct Steering {
    queue: Arc<Mutex<VecDeque<String>>>,
}

impl Steering {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue one steering message for the active turn.
    pub fn push(&self, message: impl Into<String>) {
        let message = message.into();
        if message.trim().is_empty() {
            return;
        }
        self.lock().push_back(message);
    }

    /// Take the oldest steering message, if any. Delivering one message at a
    /// time matches Pi's default steering mode.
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
}
