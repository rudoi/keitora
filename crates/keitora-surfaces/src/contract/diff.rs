//! The Diff contract: a worktree's changes against its diff base.

use super::*;

/// An unknown project or worktree, and a configured worktree with no folder, are
/// `NotFound` on every diff call; a watch on one is harmless.
pub fn diff_refuses_an_unknown_or_missing_worktree(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let mut rx = b.subscribe();
    let query = crate::diff::FileDiffQuery {
        path: "src/lib.rs".into(),
        old_path: None,
        ignore_ws: true,
        untracked: false,
    };
    // A name that isn't one folder is no worktree either, wherever it would point.
    for (key, wt) in [
        ("gone", "alpha"),
        ("proj", "zulu"),
        ("proj", "charlie"),
        ("proj", "../alpha"),
        ("proj", "alpha/../bravo"),
        ("proj", "/repos/elsewhere"),
    ] {
        let at = format!("{key}/{wt}");
        not_found(&at, block_on(b.diff.diff_summary(key, wt, true)));
        not_found(&at, block_on(b.diff.diff_committed(key, wt, true)));
        not_found(&at, block_on(b.diff.file_diff(key, wt, &query)));
        not_found(&at, block_on(b.diff.diff_revision(key, wt)));
        not_found(&at, block_on(b.diff.diff_base(key, wt)));
        not_found(&at, block_on(b.diff.set_diff_base(key, wt, None)));
        drop(b.diff.diff_watch(key, wt));
    }
    assert_eq!(drain_told(&mut rx), []);
}

/// The changed worktree has rows; its committed rows are summary rows by path and never
/// untracked; each text file's diff counts match its row.
pub fn diff_rows_agree_with_each_other(make: Make) {
    use crate::diff::{DiffStatus, FileDiffQuery};
    let s = make(&World::standard());
    let b = &s.keitora;
    let (key, wt) = CHANGED;
    let rows = block_on(b.diff.diff_summary(key, wt, true)).unwrap();
    assert!(!rows.is_empty(), "no rows for {key}/{wt}");
    let committed = block_on(b.diff.diff_committed(key, wt, true)).unwrap();
    for c in &committed {
        assert_ne!(c.status, DiffStatus::Untracked, "{c:?}");
        assert!(
            rows.iter().any(|r| r.path == c.path),
            "committed row not in the summary: {c:?}"
        );
    }
    for r in rows.iter().filter(|r| !r.binary) {
        let d = block_on(b.diff.file_diff(key, wt, &FileDiffQuery::for_row(r, true))).unwrap();
        if d.truncated {
            continue;
        }
        let lines = d.hunks.iter().flat_map(|h| &h.lines);
        let (added, deleted) = lines.fold((0, 0), |(add, del), l| match l.kind {
            crate::diff::DiffLineKind::Add => (add + 1, del),
            crate::diff::DiffLineKind::Del => (add, del + 1),
            _ => (add, del),
        });
        assert_eq!((added, deleted), (r.added, r.deleted), "{}", r.path);
    }
}

/// A base ref that doesn't exist is reported by `diff_base` and empties the diff;
/// clearing it brings the rows back.
pub fn a_broken_base_empties_the_diff_until_cleared(make: Make) {
    use crate::diff::DiffBase;
    let s = make(&World::standard());
    let b = &s.keitora;
    let (key, wt) = CHANGED;
    assert_eq!(block_on(b.diff.diff_base(key, wt)).unwrap().error, None);
    let gone = DiffBase::Ref {
        name: "gone".into(),
    };
    block_on(b.diff.set_diff_base(key, wt, Some(gone))).unwrap();
    let info = block_on(b.diff.diff_base(key, wt)).unwrap();
    assert_eq!(info.error.as_deref(), Some("base ref 'gone' not found"));
    assert_eq!(block_on(b.diff.diff_summary(key, wt, true)).unwrap(), []);
    assert_eq!(block_on(b.diff.diff_committed(key, wt, true)).unwrap(), []);
    block_on(b.diff.set_diff_base(key, wt, None)).unwrap();
    assert_eq!(block_on(b.diff.diff_base(key, wt)).unwrap().error, None);
    assert!(!block_on(b.diff.diff_summary(key, wt, true))
        .unwrap()
        .is_empty());
}

/// Setting a base announces it once, for the project, and changes no worktree.
pub fn set_diff_base_tells_once_and_keeps_the_worktrees(make: Make) {
    use crate::diff::DiffBase;
    let s = make(&World::standard());
    let b = &s.keitora;
    let (key, wt) = CHANGED;
    let before = block_on(b.projects.worktrees()).unwrap();
    let mut rx = b.subscribe();
    let tip = DiffBase::Ref {
        name: "main".into(),
    };
    block_on(b.diff.set_diff_base(key, wt, Some(tip))).unwrap();
    let ev = drain(&mut rx);
    let told: Vec<&Event> = ev
        .iter()
        .filter(|e| matches!(e, Event::DiffBaseChanged { .. }))
        .collect();
    assert_eq!(
        told,
        [&Event::DiffBaseChanged { key: key.into() }],
        "{ev:?}"
    );
    assert_eq!(block_on(b.projects.worktrees()).unwrap(), before);
}

/// While a watch is held, the revision is stable when nothing changes; the guard drops
/// without hanging.
pub fn a_watched_revision_holds_still(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let (key, wt) = CHANGED;
    let guard = b.diff.diff_watch(key, wt);
    // One warm-up read, so a backend that starts watching on its first read has.
    block_on(b.diff.diff_summary(key, wt, true)).unwrap();
    let mut agreed = false;
    // A backend that watches asynchronously may move once while the watch starts.
    for _ in 0..50 {
        let x = block_on(b.diff.diff_revision(key, wt)).unwrap();
        let y = block_on(b.diff.diff_revision(key, wt)).unwrap();
        if x == y {
            agreed = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(agreed, "the revision kept moving while watched");
    drop(guard);
}

/// One `#[test]` per diff contract, over the subjects `$make` (`fn(&World) -> Subject`)
/// builds.
#[macro_export]
macro_rules! diff_contract {
    ($make:expr) => {
        mod diff_contract {
            #[allow(unused_imports)]
            use super::*;
            use $crate::contract as c;

            fn make(world: &c::World) -> c::Subject {
                ($make)(world)
            }

            #[test]
            fn diff_refuses_an_unknown_or_missing_worktree() {
                c::diff::diff_refuses_an_unknown_or_missing_worktree(&make);
            }
            #[test]
            fn diff_rows_agree_with_each_other() {
                c::diff::diff_rows_agree_with_each_other(&make);
            }
            #[test]
            fn a_broken_base_empties_the_diff_until_cleared() {
                c::diff::a_broken_base_empties_the_diff_until_cleared(&make);
            }
            #[test]
            fn set_diff_base_tells_once_and_keeps_the_worktrees() {
                c::diff::set_diff_base_tells_once_and_keeps_the_worktrees(&make);
            }
            #[test]
            fn a_watched_revision_holds_still() {
                c::diff::a_watched_revision_holds_still(&make);
            }
        }
    };
}
