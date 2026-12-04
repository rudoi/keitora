//! The Open lane's tag filter, ported from `src/components/board/tagFilter.ts`.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};

use keitora_surfaces::tasks::TaskWithDeps;

/// Case-insensitive first, then case-sensitive, so tags that differ only in case get a
/// stable order.
fn tag_order(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// Every tag on `tasks`, once each, sorted case-insensitively. Derived live from the
/// lane, so a tag no task carries any more drops out of the menu.
pub fn available_tags(tasks: &[TaskWithDeps]) -> Vec<String> {
    let set: BTreeSet<&str> = tasks
        .iter()
        .flat_map(|t| t.tags.iter().map(String::as_str))
        .collect();
    let mut out: Vec<String> = set.into_iter().map(String::from).collect();
    out.sort_by(|a, b| tag_order(a, b));
    out
}

/// `selected` narrowed to the tags still in `available`, in selection order. A tag that
/// left the lane stops filtering (rather than hiding every card), and is dropped so it
/// can't come back by itself; it also keeps one project's selection off another's lane.
pub fn active_selection(selected: &[String], available: &[String]) -> Vec<String> {
    if selected.is_empty() {
        return Vec::new();
    }
    let have: HashSet<&str> = available.iter().map(String::as_str).collect();
    selected
        .iter()
        .filter(|t| have.contains(t.as_str()))
        .cloned()
        .collect()
}

/// Tag options matching a search query (a case-insensitive substring). A blank query
/// returns `tags` as they are. Input order is kept.
pub fn filter_tags<'a>(tags: &'a [String], query: &str) -> Cow<'a, [String]> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Cow::Borrowed(tags);
    }
    Cow::Owned(
        tags.iter()
            .filter(|t| t.to_lowercase().contains(&q))
            .cloned()
            .collect(),
    )
}

/// Tasks carrying at least one selected tag (an inclusive OR). No selection returns
/// `tasks` as they are; with one, untagged tasks are left out.
pub fn filter_tasks_by_tags<'a>(
    tasks: &'a [TaskWithDeps],
    selected: &[String],
) -> Cow<'a, [TaskWithDeps]> {
    if selected.is_empty() {
        return Cow::Borrowed(tasks);
    }
    let want: HashSet<&str> = selected.iter().map(String::as_str).collect();
    Cow::Owned(
        tasks
            .iter()
            .filter(|t| t.tags.iter().any(|g| want.contains(g.as_str())))
            .cloned()
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::tasks::{Task, TaskStatus};

    fn task(id: i64, tags: &[&str]) -> TaskWithDeps {
        let mut t = Task::new(id, "t", TaskStatus::Open);
        t.tags = tags.iter().map(|s| s.to_string()).collect();
        TaskWithDeps::new(t)
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn ids(tasks: &[TaskWithDeps]) -> Vec<i64> {
        tasks.iter().map(|t| t.id).collect()
    }

    // ── availableTags ────────────────────────────────────────────────────────

    #[test]
    fn available_tags_is_the_sorted_union() {
        let tasks = [
            task(1, &["ui", "bug"]),
            task(2, &["bug", "infra"]),
            task(3, &["ui"]),
        ];
        assert_eq!(available_tags(&tasks), ["bug", "infra", "ui"]);
    }

    #[test]
    fn available_tags_sorts_case_insensitively() {
        let tasks = [
            task(1, &["Zebra"]),
            task(2, &["apple"]),
            task(3, &["Mango"]),
        ];
        assert_eq!(available_tags(&tasks), ["apple", "Mango", "Zebra"]);
    }

    #[test]
    fn available_tags_is_empty_without_tags() {
        assert!(available_tags(&[task(1, &[]), task(2, &[])]).is_empty());
        assert!(available_tags(&[]).is_empty());
    }

    #[test]
    fn available_tags_orders_case_only_twins_deterministically() {
        let a = available_tags(&[task(1, &["bug"]), task(2, &["Bug"])]);
        let b = available_tags(&[task(1, &["Bug"]), task(2, &["bug"])]);
        assert_eq!(a, b);
        let mut sorted = a.clone();
        sorted.sort();
        assert_eq!(sorted, ["Bug", "bug"]);
    }

    // ── filterTags ───────────────────────────────────────────────────────────

    fn opts() -> Vec<String> {
        s(&["bug", "infra", "ui", "UX"])
    }

    #[test]
    fn filter_tags_passes_a_blank_query_through() {
        let tags = opts();
        assert!(
            matches!(filter_tags(&tags, ""), Cow::Borrowed(b) if std::ptr::eq(b, tags.as_slice()))
        );
    }

    #[test]
    fn filter_tags_passes_a_whitespace_query_through() {
        let tags = opts();
        assert!(matches!(filter_tags(&tags, "   "), Cow::Borrowed(_)));
    }

    #[test]
    fn filter_tags_matches_case_insensitively() {
        let tags = opts();
        assert_eq!(&*filter_tags(&tags, "UI"), s(&["ui"]));
        assert_eq!(&*filter_tags(&tags, "ux"), s(&["UX"]));
    }

    #[test]
    fn filter_tags_matches_a_substring() {
        assert_eq!(&*filter_tags(&opts(), "fra"), s(&["infra"]));
    }

    #[test]
    fn filter_tags_is_empty_when_nothing_matches() {
        assert!(filter_tags(&opts(), "zzz").is_empty());
    }

    #[test]
    fn filter_tags_keeps_input_order() {
        let tags = s(&["ui", "bug", "guiding", "ubiquity"]);
        assert_eq!(&*filter_tags(&tags, "u"), tags);
    }

    // ── activeSelection ──────────────────────────────────────────────────────

    #[test]
    fn active_selection_of_nothing_is_nothing() {
        assert!(active_selection(&[], &s(&["ui", "bug"])).is_empty());
    }

    #[test]
    fn active_selection_keeps_existing_tags_in_selection_order() {
        assert_eq!(
            active_selection(&s(&["ui", "bug"]), &s(&["bug", "infra", "ui"])),
            ["ui", "bug"]
        );
    }

    #[test]
    fn active_selection_drops_vanished_tags() {
        assert_eq!(
            active_selection(&s(&["ui", "gone"]), &s(&["ui", "bug"])),
            ["ui"]
        );
    }

    #[test]
    fn active_selection_is_empty_when_every_tag_vanished() {
        assert!(active_selection(&s(&["ui"]), &[]).is_empty());
    }

    // ── filterTasksByTags ────────────────────────────────────────────────────

    fn lane() -> Vec<TaskWithDeps> {
        vec![
            task(1, &["ui"]),
            task(2, &["bug", "infra"]),
            task(3, &["ui", "bug"]),
            task(4, &[]),
        ]
    }

    #[test]
    fn no_selection_passes_the_tasks_through() {
        let tasks = lane();
        assert!(matches!(
            filter_tasks_by_tags(&tasks, &[]),
            Cow::Borrowed(b) if std::ptr::eq(b, tasks.as_slice())
        ));
    }

    #[test]
    fn one_tag_keeps_the_tasks_carrying_it() {
        assert_eq!(ids(&filter_tasks_by_tags(&lane(), &s(&["ui"]))), [1, 3]);
    }

    #[test]
    fn several_tags_are_an_inclusive_or() {
        assert_eq!(
            ids(&filter_tasks_by_tags(&lane(), &s(&["ui", "infra"]))),
            [1, 2, 3]
        );
    }

    #[test]
    fn untagged_tasks_drop_out_under_a_filter() {
        assert!(!ids(&filter_tasks_by_tags(&lane(), &s(&["ui"]))).contains(&4));
    }

    #[test]
    fn a_tag_matching_nothing_leaves_nothing() {
        assert!(filter_tasks_by_tags(&lane(), &s(&["nonexistent"])).is_empty());
    }
}
