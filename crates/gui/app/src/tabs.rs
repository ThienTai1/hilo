//! Pure tab-set model for one window. One tab owns one session workspace.

use std::collections::HashMap;

/// Stable identifier for a tab within a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TabId(pub u64);

/// Display metadata the shell renders in the tab strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabMeta {
    pub id: TabId,
    pub title: String,
    pub running: bool,
    /// A modal (approval/question) is waiting in a non-active tab.
    pub attention: bool,
}

/// Ordered tabs plus the active tab. The invariant is: when tabs are
/// non-empty, `active` is always `Some` and refers to an existing tab.
#[derive(Debug, Default)]
pub struct TabSet {
    tabs: Vec<TabMeta>,
    active: Option<TabId>,
    next_id: u64,
}

impl TabSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&mut self, title: impl Into<String>) -> TabId {
        let id = TabId(self.next_id);
        self.next_id += 1;
        let index = self
            .active
            .and_then(|active| self.index_of(active))
            .map(|index| index + 1)
            .unwrap_or(self.tabs.len());
        self.tabs.insert(
            index,
            TabMeta {
                id,
                title: title.into(),
                running: false,
                attention: false,
            },
        );
        self.active = Some(id);
        id
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn tabs(&self) -> &[TabMeta] {
        &self.tabs
    }

    pub fn active_id(&self) -> Option<TabId> {
        self.active
    }

    pub fn active_meta(&self) -> Option<&TabMeta> {
        self.active.and_then(|id| self.meta(id))
    }

    pub fn meta(&self, id: TabId) -> Option<&TabMeta> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    pub fn activate(&mut self, id: TabId) -> bool {
        if self.index_of(id).is_some() {
            self.active = Some(id);
            true
        } else {
            false
        }
    }

    pub fn activate_index(&mut self, index: usize) -> bool {
        if let Some(tab) = self.tabs.get(index) {
            self.active = Some(tab.id);
            true
        } else {
            false
        }
    }

    /// Cycle relative to the active tab, wrapping around.
    pub fn cycle(&mut self, forward: bool) -> Option<TabId> {
        if self.tabs.is_empty() {
            return None;
        }
        let current = self
            .active
            .and_then(|active| self.index_of(active))
            .unwrap_or(0);
        let len = self.tabs.len();
        let next = if forward {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        self.active = Some(self.tabs[next].id);
        self.active
    }

    /// Remove a tab and pick the neighbour that becomes active when the
    /// removed tab was active. Returns the new active tab, or `None` when the
    /// set is now empty.
    pub fn close(&mut self, id: TabId) -> Option<TabId> {
        let index = self.index_of(id)?;
        self.tabs.remove(index);
        if self.active == Some(id) {
            self.active = if self.tabs.is_empty() {
                None
            } else {
                let next = index.min(self.tabs.len() - 1);
                Some(self.tabs[next].id)
            };
        }
        self.active
    }

    pub fn set_title(&mut self, id: TabId, title: impl Into<String>) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.title = title.into();
        }
    }

    pub fn set_running(&mut self, id: TabId, running: bool) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.running = running;
        }
    }

    pub fn set_attention(&mut self, id: TabId, attention: bool) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.attention = attention;
        }
    }

    /// Check that active still points at an existing tab (defensive helper).
    pub fn active_is_valid(&self) -> bool {
        self.active
            .is_none_or(|id| self.tabs.iter().any(|tab| tab.id == id))
    }
}

/// What closing a tab should do given whether its workspace is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    /// Close immediately (the tab is idle).
    Close,
    /// Ask the user whether to cancel the running turn and close.
    ConfirmCancel,
}

pub fn close_action(running: bool) -> CloseAction {
    if running {
        CloseAction::ConfirmCancel
    } else {
        CloseAction::Close
    }
}

/// Map from tab id to per-tab runtime data, used by the GPUI shell.
pub struct TabMap<T>(HashMap<TabId, T>);

impl<T> Default for TabMap<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T> TabMap<T> {
    pub fn insert(&mut self, id: TabId, value: T) -> Option<T> {
        self.0.insert(id, value)
    }

    pub fn remove(&mut self, id: TabId) -> Option<T> {
        self.0.remove(&id)
    }

    pub fn get(&self, id: TabId) -> Option<&T> {
        self.0.get(&id)
    }

    pub fn get_mut(&mut self, id: TabId) -> Option<&mut T> {
        self.0.get_mut(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_after_active_and_activates_new_tab() {
        let mut tabs = TabSet::new();
        let first = tabs.open("one");
        let second = tabs.open("two");
        assert_eq!(tabs.active_id(), Some(second));
        assert_eq!(
            tabs.tabs()
                .iter()
                .map(|tab| tab.title.as_str())
                .collect::<Vec<_>>(),
            vec!["one", "two"]
        );
        tabs.activate(first);
        let third = tabs.open("three");
        assert_eq!(
            tabs.tabs()
                .iter()
                .map(|tab| tab.title.as_str())
                .collect::<Vec<_>>(),
            vec!["one", "three", "two"]
        );
        assert_eq!(tabs.active_id(), Some(third));
        assert!(tabs.active_is_valid());
    }

    #[test]
    fn closes_active_tab_and_selects_neighbour() {
        let mut tabs = TabSet::new();
        let a = tabs.open("a");
        let b = tabs.open("b");
        let c = tabs.open("c");
        tabs.activate(b);
        assert_eq!(tabs.close(b), Some(c));
        assert_eq!(tabs.close(c), Some(a));
        assert_eq!(tabs.close(a), None);
        assert!(tabs.is_empty());
    }

    #[test]
    fn closing_inactive_tab_keeps_active() {
        let mut tabs = TabSet::new();
        let a = tabs.open("a");
        let b = tabs.open("b");
        tabs.activate(b);
        assert_eq!(tabs.close(a), Some(b));
        assert_eq!(tabs.active_id(), Some(b));
    }

    #[test]
    fn cycles_forward_and_backward_with_wrap() {
        let mut tabs = TabSet::new();
        let a = tabs.open("a");
        let b = tabs.open("b");
        tabs.activate(a);
        assert_eq!(tabs.cycle(true), Some(b));
        assert_eq!(tabs.cycle(true), Some(a));
        assert_eq!(tabs.cycle(false), Some(b));
    }

    #[test]
    fn activates_by_index_and_updates_meta() {
        let mut tabs = TabSet::new();
        let a = tabs.open("a");
        let b = tabs.open("b");
        assert!(tabs.activate_index(0));
        assert_eq!(tabs.active_id(), Some(a));
        assert!(!tabs.activate_index(9));
        tabs.set_title(a, "renamed");
        tabs.set_running(a, true);
        tabs.set_attention(a, true);
        let meta = tabs.meta(a).unwrap();
        assert_eq!(meta.title, "renamed");
        assert!(meta.running);
        assert!(meta.attention);
        assert!(tabs.meta(b).is_some());
    }

    #[test]
    fn closing_running_tab_requires_confirmation() {
        assert_eq!(close_action(false), CloseAction::Close);
        assert_eq!(close_action(true), CloseAction::ConfirmCancel);
    }

    #[test]
    fn tab_map_routes_by_id_and_removes() {
        let mut list = TabSet::new();
        let a = list.open("a");
        let b = list.open("b");
        let mut map = TabMap::default();
        map.insert(a, "state-a");
        map.insert(b, "state-b");
        assert_eq!(map.get(a), Some(&"state-a"));
        assert_eq!(map.get(b), Some(&"state-b"));
        assert_eq!(map.remove(a), Some("state-a"));
        assert!(map.get(a).is_none());
        assert_eq!(map.get(b), Some(&"state-b"));
    }
}
