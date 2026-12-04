//! Ordering of the rail's project groups while a drag reorder is in flight
//! (`src/lib/railOrder.ts`). The rail shows a dropped order straight away (an override)
//! and keeps it until the registry's own order catches up, or drops it when the registry
//! changes under it. Keyed by registry key.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::rail::drop::{is_noop_slot, landing_index};

/// Whether `a` and `b` hold the same keys in the same order.
pub fn same_order<S: AsRef<str>, T: AsRef<str>>(a: &[S], b: &[T]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.as_ref() == y.as_ref())
}

/// Whether `a` and `b` hold the same set of keys, in any order.
pub fn same_keys<K: Eq + Hash>(
    a: impl IntoIterator<Item = K>,
    b: impl IntoIterator<Item = K>,
) -> bool {
    let a: HashSet<K> = a.into_iter().collect();
    let b: HashSet<K> = b.into_iter().collect();
    a == b
}

/// The order after dropping `active_id` into insertion `slot` (`keys.len()` is the end),
/// or `None` when nothing moves: a slot right around the key, out of range, or an unknown
/// key.
pub fn move_to_slot(keys: &[String], active_id: &str, slot: i64) -> Option<Vec<String>> {
    let from = keys.iter().position(|k| k == active_id)?;
    if slot < 0 || slot > keys.len() as i64 {
        return None;
    }
    let slot = slot as usize;
    if is_noop_slot(slot, from) {
        return None;
    }
    let mut out = keys.to_vec();
    let item = out.remove(from);
    out.insert(landing_index(slot, from), item);
    Some(out)
}

/// The override still worth showing once the registry reports `incoming`: `None` when the
/// registry caught up or holds a different set of projects; otherwise the override.
pub fn settle_override(override_: Option<&[String]>, incoming: &[String]) -> Option<Vec<String>> {
    let o = override_?;
    if same_order(o, incoming) || !same_keys(o.iter(), incoming.iter()) {
        return None;
    }
    Some(o.to_vec())
}

/// `items` in `order` (by `key_of`). Items missing from `order` keep their relative order
/// at the end; keys in `order` with no item are skipped.
pub fn apply_order<T: Clone>(
    items: &[T],
    order: Option<&[String]>,
    key_of: impl Fn(&T) -> &str,
) -> Vec<T> {
    let Some(order) = order else {
        return items.to_vec();
    };
    let mut by_key: HashMap<&str, &T> = items.iter().map(|it| (key_of(it), it)).collect();
    let mut out = Vec::with_capacity(items.len());
    for k in order {
        if let Some(it) = by_key.remove(k.as_str()) {
            out.push(it.clone());
        }
    }
    for it in items {
        if by_key.contains_key(key_of(it)) {
            out.push(it.clone());
        }
    }
    out
}

/// Identifies one `LatestWins::submit` call, so its caller can be told how it settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ticket(pub u64);

/// What `LatestWins::submit` asks the caller to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Submit<A> {
    /// Nothing is in flight: run this now, then call `finish`.
    RunNow(Ticket, A),
    /// A run is in flight: this call waits. `replaced` is an earlier waiting call that
    /// will now never run; it settles as done without running.
    Queued {
        ticket: Ticket,
        replaced: Option<Ticket>,
    },
}

/// Saves that run one at a time, in call order, where a call made while one is in flight
/// replaces any call still waiting: rapid drops land in order and the latest wins. The
/// TS `latestWins` wrapper as plain state: the store owns the in-flight task and calls
/// `finish` when it settles (whatever its outcome, which belongs to its own caller).
#[derive(Debug)]
pub struct LatestWins<A> {
    busy: bool,
    waiting: Option<(Ticket, A)>,
    next: u64,
}

impl<A> Default for LatestWins<A> {
    fn default() -> Self {
        LatestWins {
            busy: false,
            waiting: None,
            next: 0,
        }
    }
}

impl<A> LatestWins<A> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a run is in flight.
    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Ask for a run of `arg`.
    pub fn submit(&mut self, arg: A) -> Submit<A> {
        let ticket = Ticket(self.next);
        self.next += 1;
        if !self.busy {
            self.busy = true;
            return Submit::RunNow(ticket, arg);
        }
        let replaced = self.waiting.replace((ticket, arg)).map(|(t, _)| t);
        Submit::Queued { ticket, replaced }
    }

    /// The in-flight run settled: the waiting call to run next, if any (still busy), else
    /// idle.
    pub fn finish(&mut self) -> Option<(Ticket, A)> {
        let next = self.waiting.take();
        self.busy = next.is_some();
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|s| s.to_string()).collect()
    }

    fn keys() -> Vec<String> {
        v(&["a", "b", "c", "d"])
    }

    // settleOverride
    #[test]
    fn settle_is_none_with_no_override() {
        assert_eq!(settle_override(None, &keys()), None);
    }

    #[test]
    fn settle_clears_once_the_incoming_order_matches() {
        let o = v(&["b", "a", "c", "d"]);
        assert_eq!(settle_override(Some(&o), &o), None);
    }

    #[test]
    fn settle_keeps_the_override_while_the_registry_has_the_old_order() {
        let o = v(&["b", "a", "c", "d"]);
        assert_eq!(settle_override(Some(&o), &keys()), Some(o));
    }

    #[test]
    fn settle_drops_the_override_when_a_project_was_added_or_removed() {
        let o = v(&["b", "a", "c", "d"]);
        assert_eq!(settle_override(Some(&o), &v(&["a", "b", "c"])), None);
        assert_eq!(
            settle_override(Some(&o), &v(&["a", "b", "c", "d", "e"])),
            None
        );
        assert_eq!(settle_override(Some(&o), &v(&["a", "b", "c", "e"])), None);
    }

    // applyOrder
    fn keyed(order: Option<&[String]>) -> Vec<String> {
        apply_order(&keys(), order, |s| s.as_str())
    }

    #[test]
    fn apply_returns_the_items_as_they_are_with_no_order() {
        assert_eq!(keyed(None), keys());
    }

    #[test]
    fn apply_follows_the_order() {
        let o = v(&["d", "c", "b", "a"]);
        assert_eq!(keyed(Some(&o)), o);
    }

    #[test]
    fn apply_appends_unnamed_items_and_skips_keys_with_no_item() {
        assert_eq!(keyed(Some(&v(&["c", "x", "a"]))), v(&["c", "a", "b", "d"]));
    }

    // sameOrder / sameKeys
    #[test]
    fn same_order_only_for_the_same_keys_in_the_same_order() {
        assert!(same_order(&["a", "b"], &["a", "b"]));
        assert!(!same_order(&["a", "b"], &["b", "a"]));
        assert!(!same_order(&["a"], &["a", "b"]));
    }

    #[test]
    fn same_keys_compares_sets_in_any_order() {
        assert!(same_keys(["a", "b"], ["b", "a"]));
        let s1: HashSet<&str> = ["a", "b"].into();
        let s2: HashSet<&str> = ["b", "a"].into();
        assert!(same_keys(s1, s2));
        assert!(!same_keys(["a", "b"], ["a", "c"]));
        let s3: HashSet<&str> = ["a", "b"].into();
        assert!(!same_keys(["a"], s3));
    }

    // latestWins
    #[test]
    fn runs_one_at_a_time_and_the_latest_waiting_call_replaces_earlier_ones() {
        let mut lw = LatestWins::new();
        let mut ran = Vec::new();
        let mut outcomes = Vec::new();
        let names = ["a", "b", "c"];
        for name in names {
            match lw.submit(name) {
                Submit::RunNow(_, arg) => ran.push(arg),
                Submit::Queued { replaced, .. } => {
                    if let Some(t) = replaced {
                        outcomes.push(format!("{} ok", names[t.0 as usize]));
                    }
                }
            }
        }
        assert_eq!(ran, ["a"]);
        // "b" was replaced by "c" before it ran: it settles without running.
        assert_eq!(outcomes, ["b ok"]);

        outcomes.push("a ok".into());
        let (t, next) = lw.finish().unwrap();
        ran.push(next);
        assert_eq!(ran, ["a", "c"]);
        outcomes.push(format!("{} ok", names[t.0 as usize]));
        assert_eq!(lw.finish(), None);
        assert_eq!(outcomes, ["b ok", "a ok", "c ok"]);
        assert!(!lw.busy());
    }

    #[test]
    fn a_failed_run_belongs_to_its_caller_and_the_queue_keeps_going() {
        let mut lw = LatestWins::new();
        let a = lw.submit("a");
        let b = lw.submit("b");
        assert!(matches!(a, Submit::RunNow(Ticket(0), "a")));
        assert!(matches!(
            b,
            Submit::Queued {
                ticket: Ticket(1),
                replaced: None
            }
        ));
        // "a" fails; its caller hears that, and the waiting call still runs.
        assert_eq!(lw.finish(), Some((Ticket(1), "b")));
        assert_eq!(lw.finish(), None);
    }

    #[test]
    fn runs_straight_away_again_once_idle() {
        let mut lw = LatestWins::new();
        assert!(matches!(lw.submit("a"), Submit::RunNow(_, "a")));
        assert_eq!(lw.finish(), None);
        assert!(matches!(lw.submit("b"), Submit::RunNow(_, "b")));
    }

    // moveToSlot
    #[test]
    fn moves_a_key_down_into_a_later_gap() {
        assert_eq!(
            move_to_slot(&keys(), "a", 2),
            Some(v(&["b", "a", "c", "d"]))
        );
        assert_eq!(
            move_to_slot(&keys(), "a", 4),
            Some(v(&["b", "c", "d", "a"]))
        );
    }

    #[test]
    fn moves_a_key_up_into_an_earlier_gap() {
        assert_eq!(
            move_to_slot(&keys(), "d", 0),
            Some(v(&["d", "a", "b", "c"]))
        );
        assert_eq!(
            move_to_slot(&keys(), "c", 1),
            Some(v(&["a", "c", "b", "d"]))
        );
    }

    #[test]
    fn move_is_none_for_the_gaps_around_the_key() {
        assert_eq!(move_to_slot(&keys(), "b", 1), None);
        assert_eq!(move_to_slot(&keys(), "b", 2), None);
    }

    #[test]
    fn move_is_none_for_an_unknown_key_or_out_of_range_slot() {
        assert_eq!(move_to_slot(&keys(), "z", 0), None);
        assert_eq!(move_to_slot(&keys(), "a", -1), None);
        assert_eq!(move_to_slot(&keys(), "a", 5), None);
    }
}
