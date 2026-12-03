//! Which rail project groups are expanded, as a set of registry keys
//! (`src/lib/railExpanded.ts`). Nothing mutates its input; functions that may leave the
//! set unchanged return a `Cow` that borrows the input then, so callers can skip a save.

use std::borrow::Cow;
use std::collections::BTreeSet;

use crate::rail::order::same_keys;

/// The open groups' registry keys.
pub type ExpandedSet = BTreeSet<String>;

/// Open `key` if closed, close it if open.
pub fn toggle(s: &ExpandedSet, key: &str) -> ExpandedSet {
    let mut next = s.clone();
    if !next.remove(key) {
        next.insert(key.to_string());
    }
    next
}

/// Open every group in `keys`, keeping any already open.
pub fn expand_all<S: AsRef<str>>(s: &ExpandedSet, keys: &[S]) -> ExpandedSet {
    let mut next = s.clone();
    next.extend(keys.iter().map(|k| k.as_ref().to_string()));
    next
}

/// Close every group except `key`, which ends up open.
pub fn collapse_others(key: &str) -> ExpandedSet {
    BTreeSet::from([key.to_string()])
}

/// Open `key`; borrows the input when it is already open.
pub fn ensure_expanded<'a>(s: &'a ExpandedSet, key: &str) -> Cow<'a, ExpandedSet> {
    if s.contains(key) {
        return Cow::Borrowed(s);
    }
    let mut next = s.clone();
    next.insert(key.to_string());
    Cow::Owned(next)
}

/// Drop a removed project's key; borrows the input when it was not open.
pub fn forget<'a>(s: &'a ExpandedSet, key: &str) -> Cow<'a, ExpandedSet> {
    if !s.contains(key) {
        return Cow::Borrowed(s);
    }
    let mut next = s.clone();
    next.remove(key);
    Cow::Owned(next)
}

/// Validate a persisted value: the open keys, or `null` when nothing has been stored yet
/// (first run, which seeds the active project open).
pub fn is_stored_expanded(v: Option<&serde_json::Value>) -> bool {
    match v {
        Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::Array(items)) => items.iter().all(|x| x.is_string()),
        _ => false,
    }
}

/// Apply a set update to the persisted value (`None`: never stored). Borrows `prev` when
/// the set did not change, and keeps `None` when an update to it leaves nothing open, so a
/// removal before the first-run seed does not cancel the seed.
pub fn apply_expanded<'a, F>(
    prev: &'a Option<Vec<String>>,
    update: F,
) -> Cow<'a, Option<Vec<String>>>
where
    F: FnOnce(&ExpandedSet) -> ExpandedSet,
{
    let cur: ExpandedSet = prev.iter().flatten().cloned().collect();
    let next = update(&cur);
    if prev.is_none() && next.is_empty() {
        return Cow::Borrowed(prev);
    }
    if prev.is_some() && same_keys(next.iter(), cur.iter()) {
        return Cow::Borrowed(prev);
    }
    Cow::Owned(Some(next.into_iter().collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn set(keys: &[&str]) -> ExpandedSet {
        keys.iter().map(|s| s.to_string()).collect()
    }

    fn sorted(s: &ExpandedSet) -> Vec<&str> {
        s.iter().map(String::as_str).collect()
    }

    #[test]
    fn toggle_opens_a_closed_group_and_closes_an_open_one() {
        let s = set(&["a"]);
        assert_eq!(sorted(&toggle(&s, "b")), ["a", "b"]);
        assert!(toggle(&s, "a").is_empty());
    }

    #[test]
    fn toggle_does_not_mutate_its_input() {
        let s = set(&["a"]);
        toggle(&s, "a");
        toggle(&s, "b");
        assert_eq!(sorted(&s), ["a"]);
    }

    #[test]
    fn expand_all_opens_every_given_group_and_keeps_the_open_ones() {
        let s = set(&["x"]);
        assert_eq!(sorted(&expand_all(&s, &["a", "b"])), ["a", "b", "x"]);
        assert_eq!(sorted(&s), ["x"]);
    }

    #[test]
    fn collapse_others_closes_every_group_but_the_given_one() {
        assert_eq!(sorted(&collapse_others("b")), ["b"]);
    }

    #[test]
    fn ensure_expanded_opens_a_closed_group_without_touching_the_input() {
        let s = set(&["a"]);
        assert_eq!(sorted(&ensure_expanded(&s, "b")), ["a", "b"]);
        assert_eq!(sorted(&s), ["a"]);
    }

    #[test]
    fn ensure_expanded_borrows_the_set_when_already_open() {
        let s = set(&["a"]);
        assert!(matches!(ensure_expanded(&s, "a"), Cow::Borrowed(b) if std::ptr::eq(b, &s)));
    }

    #[test]
    fn forget_drops_the_removed_key_without_touching_the_input() {
        let s = set(&["a", "gone", "b"]);
        assert_eq!(sorted(&forget(&s, "gone")), ["a", "b"]);
        assert_eq!(sorted(&s), ["a", "b", "gone"]);
    }

    #[test]
    fn forget_borrows_the_set_when_the_key_was_not_open() {
        let s = set(&["a"]);
        assert!(matches!(forget(&s, "b"), Cow::Borrowed(b) if std::ptr::eq(b, &s)));
    }

    #[test]
    fn stored_accepts_null_and_string_arrays() {
        assert!(is_stored_expanded(Some(&json!(null))));
        assert!(is_stored_expanded(Some(&json!([]))));
        assert!(is_stored_expanded(Some(&json!(["a", "b"]))));
    }

    #[test]
    fn stored_rejects_anything_else() {
        assert!(!is_stored_expanded(None));
        assert!(!is_stored_expanded(Some(&json!("a"))));
        assert!(!is_stored_expanded(Some(&json!(["a", 1]))));
        assert!(!is_stored_expanded(Some(&json!({ "a": true }))));
    }

    fn strs(v: &[&str]) -> Option<Vec<String>> {
        Some(v.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn apply_borrows_prev_when_the_set_is_unchanged() {
        let prev = strs(&["a", "b"]);
        let r = apply_expanded(&prev, |s| ensure_expanded(s, "a").into_owned());
        assert!(matches!(r, Cow::Borrowed(p) if std::ptr::eq(p, &prev)));
        let r = apply_expanded(&prev, |s| forget(s, "c").into_owned());
        assert!(matches!(r, Cow::Borrowed(p) if std::ptr::eq(p, &prev)));
    }

    #[test]
    fn apply_returns_a_new_list_when_the_set_changes() {
        let r = apply_expanded(&strs(&["a"]), |s| toggle(s, "b")).into_owned();
        assert_eq!(r, strs(&["a", "b"]));
        let prev = strs(&["a", "gone"]);
        let r = apply_expanded(&prev, |s| forget(s, "gone").into_owned());
        assert_eq!(r.into_owned(), strs(&["a"]));
    }

    #[test]
    fn apply_keeps_the_never_stored_none_when_nothing_opens() {
        let r = apply_expanded(&None, |s| forget(s, "a").into_owned());
        assert_eq!(r.into_owned(), None);
    }

    #[test]
    fn apply_stores_from_none_once_something_opens() {
        let r = apply_expanded(&None, |s| ensure_expanded(s, "a").into_owned());
        assert_eq!(r.into_owned(), strs(&["a"]));
    }

    #[test]
    fn apply_stores_an_empty_list_when_the_last_group_closes() {
        let prev = strs(&["a"]);
        let r = apply_expanded(&prev, |s| toggle(s, "a"));
        assert_eq!(r.into_owned(), Some(Vec::new()));
    }
}
