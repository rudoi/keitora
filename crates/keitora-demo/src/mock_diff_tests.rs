use super::*;
use keitora_surfaces::diff::TOKEN_CLASSES;

fn wts() -> Vec<String> {
    ["main", "alpha", "bravo"].map(String::from).to_vec()
}

#[test]
fn the_fixture_parses_into_the_model_types_with_real_spans() {
    let s = sources();
    assert!(s.len() >= 5);
    // Spans cover each highlighted line's code points exactly, with known classes.
    let rust = s.iter().find(|f| f.path.ends_with(".rs")).unwrap();
    for l in &rust.lines {
        let spans = l
            .spans
            .as_ref()
            .expect("a highlighted file has spans on every line");
        let covered: usize = spans.iter().map(|s| s.len).sum();
        assert_eq!(covered, l.text.chars().count(), "{:?}", l.text);
        assert!(spans
            .iter()
            .all(|s| s.cls.is_none_or(|c| (c as usize) < TOKEN_CLASSES.len())));
    }
    // Markdown isn't highlighted.
    let md = s.iter().find(|f| f.path.ends_with(".md")).unwrap();
    assert!(md.lines.iter().all(|l| l.spans.is_none()));
}

#[test]
fn change_sets_are_deterministic_and_differ_by_worktree_and_base() {
    let a = change_set("my-game", "alpha", "origin/main", false, true);
    let b = change_set("my-game", "alpha", "origin/main", false, true);
    assert_eq!(a.files, b.files);
    let paths = |c: &ChangeSet| c.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
    let other_wt = change_set("my-game", "bravo", "origin/main", false, true);
    let other_base = change_set("my-game", "alpha", "develop (tip)", false, true);
    assert!(paths(&a) != paths(&other_wt) || a.files != other_wt.files);
    assert!(paths(&a) != paths(&other_base) || a.files != other_base.files);
}

#[test]
fn every_row_has_a_diff_whose_counts_match() {
    for large in [false, true] {
        let c = change_set("proj-01", "main", "origin/main", large, false);
        for f in &c.files {
            let d = &c.diffs[&f.path];
            let adds = d
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind == DiffLineKind::Add)
                .count() as u32;
            let dels = d
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind == DiffLineKind::Del)
                .count() as u32;
            assert_eq!((f.added, f.deleted), (adds, dels), "{}", f.path);
            assert_eq!(f.binary, d.binary, "{}", f.path);
        }
    }
}

#[test]
fn hunk_headers_and_line_numbers_are_consistent() {
    let c = change_set("my-game", "main", "origin/main", true, false);
    for d in c.diffs.values() {
        for h in &d.hunks {
            let mut o = h.old_start;
            let mut n = h.new_start;
            for l in &h.lines {
                match l.kind {
                    DiffLineKind::Context => {
                        assert_eq!((l.old_no, l.new_no), (Some(o), Some(n)));
                        o += 1;
                        n += 1;
                    }
                    DiffLineKind::Del => {
                        assert_eq!((l.old_no, l.new_no), (Some(o), None));
                        o += 1;
                    }
                    DiffLineKind::Add => {
                        assert_eq!((l.old_no, l.new_no), (None, Some(n)));
                        n += 1;
                    }
                }
            }
            assert_eq!(o - h.old_start, h.old_lines, "{}", h.header);
            assert_eq!(n - h.new_start, h.new_lines, "{}", h.header);
            assert!(h.header.starts_with("@@ -"), "{}", h.header);
        }
    }
}

#[test]
fn the_normal_set_mixes_every_status_and_shape() {
    let c = change_set("my-game", "main", "origin/main", false, false);
    let has = |s: DiffStatus| c.files.iter().any(|f| f.status == s);
    for s in [
        DiffStatus::Added,
        DiffStatus::Modified,
        DiffStatus::Deleted,
        DiffStatus::Untracked,
    ] {
        assert!(has(s), "{s:?}");
    }
    assert!(c.files.iter().any(|f| f.binary));
    assert!(c.files.iter().any(|f| f.path == WHITESPACE_FILE));
    // Some modified file has an uneven run (more dels than adds or the reverse).
    let uneven = c.diffs.values().any(|d| {
        d.hunks.iter().any(|h| {
            let a = h
                .lines
                .iter()
                .filter(|l| l.kind == DiffLineKind::Add)
                .count();
            let r = h
                .lines
                .iter()
                .filter(|l| l.kind == DiffLineKind::Del)
                .count();
            a > 0 && r > 0 && a != r
        })
    });
    assert!(uneven);
}

#[test]
fn renames_appear_in_some_worktree() {
    let any_rename = ["main", "alpha", "bravo", "charlie"].iter().any(|w| {
        change_set("my-game", w, "origin/main", false, true)
            .files
            .iter()
            .any(|f| f.status == DiffStatus::Renamed && f.old_path.is_some())
    });
    assert!(any_rename);
}

#[test]
fn hiding_whitespace_drops_the_whitespace_only_file() {
    let shown = change_set("my-game", "alpha", "origin/main", false, false);
    let hidden = change_set("my-game", "alpha", "origin/main", false, true);
    assert!(shown.files.iter().any(|f| f.path == WHITESPACE_FILE));
    assert!(hidden.files.iter().all(|f| f.path != WHITESPACE_FILE));
}

#[test]
fn committed_rows_are_a_strict_subset_without_untracked() {
    let c = change_set("my-game", "main", "origin/main", false, true);
    let committed = c.committed_rows();
    assert!(!committed.is_empty());
    assert!(committed.len() < c.files.len());
    assert!(committed.iter().all(|f| f.status != DiffStatus::Untracked));
    assert!(committed.iter().all(|f| c.files.contains(f)));
}

#[test]
fn the_large_set_has_its_long_and_truncated_files() {
    let c = change_set("proj-01", "main", "origin/main", true, true);
    assert_eq!(c.files.len(), LARGE_FILES);
    let long = &c.diffs[LONG_FILE];
    assert!(!long.truncated);
    assert_eq!(long.hunks[0].lines.len(), LONG_FILE_LINES);
    assert!(c.diffs[TRUNCATED_FILE].truncated);
    // Like the engine: over the highlight cap or truncated means no spans.
    let spans = |path: &str| {
        c.diffs[path]
            .hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.spans.is_some())
    };
    assert!(!spans(LONG_FILE));
    assert!(!spans(TRUNCATED_FILE));
    assert!(spans(SCHEMA_FILE));
    assert_eq!(c.diffs[SCHEMA_FILE].hunks[0].lines.len(), SCHEMA_FILE_LINES);
    // Paths stay unique.
    let mut paths: Vec<&str> = c.files.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    paths.dedup();
    assert_eq!(paths.len(), LARGE_FILES);
}

#[test]
fn bases_resolve_like_the_live_backend() {
    let w = wts();
    let auto = resolve_base(&DiffBase::Auto, "alpha", &w);
    assert_eq!(
        (auto.ref_name.as_str(), auto.compare, auto.error),
        ("origin/main", Compare::MergeBase, None)
    );
    let tip = resolve_base(
        &DiffBase::Ref {
            name: "develop".into(),
        },
        "alpha",
        &w,
    );
    assert_eq!((tip.compare, tip.error), (Compare::Tip, None));
    let bad = resolve_base(
        &DiffBase::Ref {
            name: "nope".into(),
        },
        "alpha",
        &w,
    );
    assert_eq!(bad.error.as_deref(), Some("base ref 'nope' not found"));
    let fork = resolve_base(
        &DiffBase::ForkPoint {
            parent: "origin/bravo".into(),
        },
        "alpha",
        &w,
    );
    assert_eq!((fork.compare, fork.error), (Compare::MergeBase, None));
    let bad_fork = resolve_base(&DiffBase::ForkPoint { parent: "x".into() }, "alpha", &w);
    assert_eq!(
        bad_fork.error.as_deref(),
        Some("fork-point parent 'x' not found")
    );
    let up = resolve_base(&DiffBase::Upstream, "alpha", &w);
    assert_eq!(up.ref_name, "origin/alpha");
    let none = resolve_base(&DiffBase::Upstream, "main", &w);
    assert_eq!(
        none.error.as_deref(),
        Some("no upstream is configured for this branch")
    );
}

#[test]
fn hunks_never_overlap_and_run_forward() {
    for wt in ["main", "alpha", "bravo", "charlie"] {
        let c = change_set("my-game", wt, "origin/main", true, false);
        for (path, d) in &c.diffs {
            let mut new_end = 0;
            // A deleted file's one hunk has no new side.
            for h in d.hunks.iter().filter(|h| h.new_start > 0) {
                assert!(h.new_start > new_end, "{path}: {}", h.header);
                new_end = h.new_start + h.new_lines;
            }
        }
    }
}
