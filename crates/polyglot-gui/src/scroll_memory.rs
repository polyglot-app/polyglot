//! Generic in-memory scroll position store for virtualized GPUI [`ListState`] views.

use gpui_kit::{ListOffset, ListState, px};
use std::collections::HashMap;
use std::hash::Hash;

/// Remembers the last [`ListOffset`] per logical scope key `K` in memory so navigating away from
/// a virtualized list and returning restores the user's previous scroll position.
#[derive(Debug, Clone)]
pub struct ScrollPositionMemory<K> {
    active_key: Option<K>,
    offsets: HashMap<K, ListOffset>,
}

impl<K> Default for ScrollPositionMemory<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> ScrollPositionMemory<K> {
    /// Creates an empty scroll position store.
    pub fn new() -> Self {
        Self {
            active_key: None,
            offsets: HashMap::new(),
        }
    }

    /// Returns the currently active scope key, if any.
    pub fn active_key(&self) -> Option<&K> {
        self.active_key.as_ref()
    }

    /// Clears all remembered scroll positions and resets the active key.
    pub fn clear(&mut self) {
        self.active_key = None;
        self.offsets.clear();
    }
}

impl<K: Eq + Hash + Clone> ScrollPositionMemory<K> {
    /// Captures the current [`ListOffset`] from `list_state` under the currently active key.
    ///
    /// Does nothing if no active key is set or `list_state` is currently empty.
    pub fn save_active(&mut self, list_state: &ListState) {
        if let Some(key) = self.active_key.as_ref()
            && list_state.item_count() > 0
        {
            self.offsets
                .insert(key.clone(), list_state.logical_scroll_top());
        }
    }

    /// Saves the current active scope's scroll offset from `list_state` and switches the active
    /// scope key to `next_key`.
    pub fn switch_to(&mut self, next_key: K, list_state: &ListState) {
        self.save_active(list_state);
        self.active_key = Some(next_key);
    }

    /// Restores the remembered [`ListOffset`] for the active key into `list_state`, clamping
    /// `item_ix` to `item_count - 1` when the list has shrunk.
    ///
    /// Returns `true` when a remembered offset was applied.
    pub fn restore_active(&self, list_state: &ListState) -> bool {
        let count = list_state.item_count();
        if count == 0 {
            return false;
        }
        let Some(key) = self.active_key.as_ref() else {
            return false;
        };
        let Some(&saved) = self.offsets.get(key) else {
            return false;
        };
        let clamped = if saved.item_ix < count {
            saved
        } else {
            ListOffset {
                item_ix: count - 1,
                offset_in_item: px(0.),
            }
        };
        list_state.scroll_to(clamped);
        true
    }

    /// Returns the remembered [`ListOffset`] for `key`, if any.
    pub fn get(&self, key: &K) -> Option<ListOffset> {
        self.offsets.get(key).copied()
    }

    /// Removes any remembered scroll position for `key`.
    pub fn remove(&mut self, key: &K) {
        self.offsets.remove(key);
    }
}
