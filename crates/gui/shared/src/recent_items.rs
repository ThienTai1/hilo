//! Bounded most-recently-used list shared by prompt history, recent projects,
//! and recent sessions.

/// A small MRU list with stable ordering: newest first, no duplicates.
#[derive(Debug, Clone)]
pub struct RecentItems<T> {
    items: Vec<T>,
    limit: usize,
}

impl<T: PartialEq> RecentItems<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            items: Vec::new(),
            limit: limit.max(1),
        }
    }

    pub fn push(&mut self, item: T) {
        if let Some(index) = self.items.iter().position(|existing| *existing == item) {
            self.items.remove(index);
        }
        self.items.insert(0, item);
        self.items.truncate(self.limit);
    }

    pub fn items(&self) -> &[T] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_newest_first_and_deduplicates() {
        let mut recent = RecentItems::new(3);
        recent.push("a");
        recent.push("b");
        recent.push("c");
        recent.push("a");
        assert_eq!(recent.items(), &["a", "c", "b"]);
        recent.push("d");
        assert_eq!(recent.items(), &["d", "a", "c"]);
    }

    #[test]
    fn limit_is_at_least_one() {
        let mut recent = RecentItems::new(0);
        recent.push(1);
        recent.push(2);
        assert_eq!(recent.items(), &[2]);
    }
}
