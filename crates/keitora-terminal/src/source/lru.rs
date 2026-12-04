//! What the two sources share: lanes kept in least-recently-used order, and
//! how a pane's event stream is ended.

use std::collections::HashMap;

use super::PaneEvent;

/// Per-lane values stamped with a use clock, so the least recently used one
/// can be found and the lanes listed in that order.
#[derive(Debug)]
pub struct LruLanes<T> {
    entries: HashMap<String, (u64, T)>,
    clock: u64,
}

impl<T> Default for LruLanes<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
        }
    }
}

impl<T> LruLanes<T> {
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Put `value` in for `lane`, as just used.
    pub fn insert(&mut self, lane: &str, value: T) {
        let now = self.tick();
        self.entries.insert(lane.to_string(), (now, value));
    }

    /// Mark `lane` as just used (no-op for an unknown lane).
    pub fn touch(&mut self, lane: &str) {
        let now = self.tick();
        if let Some(e) = self.entries.get_mut(lane) {
            e.0 = now;
        }
    }

    pub fn get(&self, lane: &str) -> Option<&T> {
        self.entries.get(lane).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, lane: &str) -> Option<&mut T> {
        self.entries.get_mut(lane).map(|(_, v)| v)
    }

    pub fn remove(&mut self, lane: &str) -> Option<T> {
        self.entries.remove(lane).map(|(_, v)| v)
    }

    pub fn keys(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }

    /// How many values match `keep`.
    pub fn count(&self, keep: impl Fn(&str, &T) -> bool) -> usize {
        self.entries.iter().filter(|(k, (_, v))| keep(k, v)).count()
    }

    /// The least recently used lane whose value matches `keep`.
    pub fn lru(&self, keep: impl Fn(&T) -> bool) -> Option<String> {
        self.entries
            .iter()
            .filter(|(_, (_, v))| keep(v))
            .min_by_key(|(_, (t, _))| *t)
            .map(|(k, _)| k.clone())
    }

    /// The lanes whose values match `keep`, least recently used first.
    pub fn ordered(&self, keep: impl Fn(&T) -> bool) -> Vec<String> {
        let mut lanes: Vec<(u64, &String)> = self
            .entries
            .iter()
            .filter(|(_, (_, v))| keep(v))
            .map(|(k, (t, _))| (*t, k))
            .collect();
        lanes.sort();
        lanes.into_iter().map(|(_, k)| k.clone()).collect()
    }
}

/// End a pane's stream: send `last` (if any), then close it, so the receiver
/// sees `last` and then the end.
pub fn end_stream(tx: &async_channel::Sender<PaneEvent>, last: Option<PaneEvent>) {
    if let Some(ev) = last {
        let _ = tx.try_send(ev);
    }
    tx.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lanes_order_by_last_use_and_filters_apply() {
        let mut l: LruLanes<bool> = LruLanes::default();
        l.insert("a", true);
        l.insert("b", false);
        l.insert("c", true);
        assert_eq!(l.ordered(|_| true), vec!["a", "b", "c"]);
        l.touch("a");
        assert_eq!(l.ordered(|_| true), vec!["b", "c", "a"]);
        assert_eq!(l.ordered(|v| *v), vec!["c", "a"]);
        assert_eq!(l.lru(|v| *v).as_deref(), Some("c"));
        assert_eq!(l.lru(|_| true).as_deref(), Some("b"));
        assert_eq!(l.count(|_, v| *v), 2);
        assert_eq!(l.count(|k, _| k != "a"), 2);
        l.touch("missing");
        *l.get_mut("b").unwrap() = true;
        assert_eq!(l.get("b"), Some(&true));
        assert_eq!(l.remove("b"), Some(true));
        assert_eq!(l.get("b"), None);
        let mut keys = l.keys();
        keys.sort();
        assert_eq!(keys, vec!["a", "c"]);
        // Re-inserting a lane makes it the most recently used.
        l.insert("c", false);
        assert_eq!(l.ordered(|_| true), vec!["a", "c"]);
    }

    #[test]
    fn end_stream_sends_the_last_event_then_closes() {
        let (tx, rx) = async_channel::unbounded();
        end_stream(&tx, Some(PaneEvent::Evicted));
        assert_eq!(rx.try_recv(), Ok(PaneEvent::Evicted));
        assert!(rx.is_closed() && rx.try_recv().is_err());
        let (tx, rx) = async_channel::unbounded::<PaneEvent>();
        end_stream(&tx, None);
        assert!(rx.is_closed() && rx.try_recv().is_err());
    }
}
