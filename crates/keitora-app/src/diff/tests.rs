//! Headless tests for the diff view on the mock backend: loading (committed first, then the
//! full summary), selection and stale answers, the tree's folders, the toggles and their
//! persistence, liveness, the base picker and its Escape layering, the body's states, and
//! the watcher's release.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{size, AnyWindowHandle, Bounds, Point, TestAppContext, WindowBounds, WindowOptions};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{px, AppContext, Entity, Subscription, Window};
use keitora_demo::mock_diff::{DiffRead, LARGE_FILES, TRUNCATED_FILE, WHITESPACE_FILE};
use keitora_demo::{Action, ActionKind, Demo};
use keitora_surfaces::diff::{Compare, DiffBase, DiffStatus};
use keitora_surfaces::ManualTimer;

use super::{DiffEvent, DiffView, Entry, Rows, TreeLine, POLL};
use crate::ids;
use crate::state_file::tests::TempDir;
use crate::state_file::StateFile;
use crate::toast::{Region, ToastKind};

struct Rig {
    handle: AnyWindowHandle,
    view: Entity<DiffView>,
    mock: Demo,
    closed: Rc<Cell<u32>>,
    _sub: Subscription,
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        super::bind_keys(cx);
    });
}

fn open_with(
    cx: &mut TestAppContext,
    mock: Demo,
    key: &str,
    worktree: &str,
    state: StateFile,
) -> Rig {
    init(cx);
    let keitora = mock.keitora();
    let (key, worktree) = (key.to_string(), worktree.to_string());
    let (handle, view) = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(1200.), px(800.)),
                })),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let events = keitora.subscribe();
                let view =
                    cx.new(|cx| DiffView::new(keitora.diff, events, &key, &worktree, state, cx));
                let handle = gpui_kit::Focusable::focus_handle(view.read(cx), cx);
                window.focus(&handle, cx);
                view
            },
        )
        .unwrap()
    });
    let closed = Rc::new(Cell::new(0));
    let sink = closed.clone();
    let sub = cx.update(|cx| {
        cx.subscribe(&view, move |_, ev: &DiffEvent, _| match ev {
            DiffEvent::Close => sink.set(sink.get() + 1),
        })
    });
    let r = Rig {
        handle,
        view,
        mock,
        closed,
        _sub: sub,
    };
    r.frame(cx);
    r
}

fn mock(scenario: &str) -> Demo {
    Demo::named(scenario, Arc::new(ManualTimer::new())).unwrap()
}

fn open(cx: &mut TestAppContext, scenario: &str) -> Rig {
    let key = if scenario == "large" {
        "proj-01"
    } else {
        "my-game"
    };
    let wt = if scenario == "large" { "main" } else { "alpha" };
    open_with(cx, mock(scenario), key, wt, StateFile::memory())
}

impl Rig {
    fn frame(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.update_window(self.handle, |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn act(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut gpui_kit::App)) {
        cx.update_window(self.handle, |_, w, cx| {
            w.render_frame(cx);
            f(w, cx)
        })
        .unwrap();
        self.frame(cx);
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        self.act(cx, |w, cx| w.click(id, cx));
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.act(cx, |w, cx| w.press(key, cx));
    }

    fn exists(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> bool {
        let id = id.into();
        cx.update_window(self.handle, |_, w, cx| {
            w.render_frame(cx);
            w.try_find(id).is_some()
        })
        .unwrap()
    }

    fn texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.update_window(self.handle, |_, w, cx| {
            w.render_frame(cx);
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_string())
                .collect()
        })
        .unwrap()
    }

    fn has_text(&self, cx: &mut TestAppContext, needle: &str) -> bool {
        self.texts(cx).iter().any(|t| t.contains(needle))
    }

    fn read<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&DiffView) -> R) -> R {
        cx.read(|cx| f(self.view.read(cx)))
    }

    fn update(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut DiffView, &mut Window, &mut gpui::Context<DiffView>),
    ) {
        let view = self.view.clone();
        self.act(cx, move |w, cx| view.update(cx, |v, cx| f(v, w, cx)));
    }

    fn selected(&self, cx: &mut TestAppContext) -> Option<String> {
        self.read(cx, |v| v.selected_file().map(|f| f.path.clone()))
    }

    fn shown_path(&self, cx: &mut TestAppContext) -> Option<String> {
        self.read(cx, |v| v.file_path().map(str::to_string))
    }

    /// The first file in the tree whose row matches `pred`.
    fn find_file(
        &self,
        cx: &mut TestAppContext,
        pred: impl Fn(&keitora_surfaces::diff::DiffFileSummary) -> bool,
    ) -> String {
        self.read(cx, |v| {
            v.files()
                .iter()
                .find(|f| pred(f))
                .map(|f| f.path.clone())
                .expect("a matching file")
        })
    }

    fn tick(&self, cx: &mut TestAppContext) {
        cx.executor().advance_clock(POLL);
        self.frame(cx);
    }
}

// ── Loading ──────────────────────────────────────────────────────────────────

#[gpui::test]
fn it_opens_with_the_tree_and_the_first_file_shown(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (files, selected, rows, settled) = r.read(cx, |v| {
        (
            v.files().len(),
            v.selected_file().map(|f| f.path.clone()),
            v.rows().len(),
            v.settled(),
        )
    });
    let summary =
        futures::executor::block_on(r.mock.keitora().diff.diff_summary("my-game", "alpha", true))
            .unwrap()
            .len();
    assert_eq!(files, summary);
    assert!(settled);
    assert!(rows > 0);
    // A file is selected (the committed list's first, kept when the full list arrives
    // with it still present) and it is the one shown.
    let sel = selected.expect("a selection");
    assert!(r.read(cx, |v| v.files().iter().any(|f| f.path == sel)));
    assert_eq!(r.shown_path(cx), Some(sel));
    assert_eq!(r.mock.diff_watchers("my-game", "alpha"), 1);
    assert!(r.exists(cx, ids::DIFF_BODY));
    // Side by side is the default.
    assert!(matches!(r.read(cx, |v| v.rows().clone()), Rows::Sbs(_)));
    assert!(r.has_text(cx, "Side-by-side (on)"));
    assert!(r.has_text(cx, "vs origin/main"));
}

#[gpui::test]
fn committed_rows_show_first_then_the_full_list(cx: &mut TestAppContext) {
    let m = mock("normal");
    m.hold_diff_reads(DiffRead::Summary);
    let r = open_with(cx, m, "my-game", "main", StateFile::memory());
    let committed = r.read(cx, |v| v.files().len());
    assert!(committed > 0);
    assert!(r.read(cx, |v| v.scanning()));
    assert!(r.has_text(cx, "scanning\u{2026}"));
    // No activity bar behind the committed list (React's `summaryLoading`).
    assert!(r.has_text(cx, "idle") || r.read(cx, |v| v.file().is_none()));
    r.mock.release_diff_reads(DiffRead::Summary);
    r.frame(cx);
    assert!(!r.read(cx, |v| v.scanning()));
    assert!(!r.has_text(cx, "scanning\u{2026}"));
    assert!(r.read(cx, |v| v.files().len()) > committed);
}

#[gpui::test]
fn a_failed_summary_shows_its_error(cx: &mut TestAppContext) {
    let m = mock("normal");
    m.fail_next_diff_read(DiffRead::Summary);
    let r = open_with(cx, m, "my-game", "alpha", StateFile::memory());
    assert!(r.has_text(cx, "injected failure"));
    // The committed rows still fill the tree.
    assert!(r.read(cx, |v| !v.files().is_empty()));
}

// ── Selection ────────────────────────────────────────────────────────────────

#[gpui::test]
fn clicking_a_file_shows_it_and_keeps_the_old_rows_until_it_loads(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let first = r.selected(cx).unwrap();
    let other = r.find_file(cx, |f| f.path != first && !f.binary);
    r.mock.hold_diff_reads(DiffRead::File);
    r.click(cx, ids::diff_file(&other));
    assert_eq!(r.selected(cx), Some(other.clone()));
    assert_eq!(r.shown_path(cx), Some(first), "the previous rows stay up");
    assert!(r.has_text(cx, "busy"), "the activity bar shows");
    r.mock.release_diff_reads(DiffRead::File);
    r.frame(cx);
    assert_eq!(r.shown_path(cx), Some(other.clone()));
    assert!(r.has_text(
        cx,
        &format!("{} (selected)", crate::diff::tree::basename(&other))
    ));
}

#[gpui::test]
fn a_stale_file_answer_is_dropped(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let first = r.selected(cx).unwrap();
    let a = r.find_file(cx, |f| f.path != first && !f.binary);
    let b = r.find_file(cx, |f| f.path != first && f.path != a && !f.binary);
    r.mock.hold_diff_reads(DiffRead::File);
    r.click(cx, ids::diff_file(&a));
    r.click(cx, ids::diff_file(&b));
    // Both answers arrive, a's first: only b's lands.
    r.mock.release_diff_reads(DiffRead::File);
    r.frame(cx);
    assert_eq!(r.shown_path(cx), Some(b));
}

#[gpui::test]
fn a_base_change_while_a_file_read_is_held_drops_the_stale_answer(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let first = r.selected(cx).unwrap();
    let other = r.find_file(cx, |f| f.path != first && !f.binary);
    r.mock.hold_diff_reads(DiffRead::File);
    r.click(cx, ids::diff_file(&other));
    let reads = r.mock.diff_reads(DiffRead::File);
    r.update(cx, |v, w, cx| {
        v.choose_base(
            Some(DiffBase::Ref {
                name: "develop".into(),
            }),
            w,
            cx,
        )
    });
    r.mock.release_diff_reads(DiffRead::File);
    r.frame(cx);
    assert!(
        r.mock.diff_reads(DiffRead::File) > reads,
        "the file reloads on the new base"
    );
    assert_eq!(
        r.read(cx, |v| v.base().map(|b| b.compare)),
        Some(Compare::Tip)
    );
}

// ── The tree ─────────────────────────────────────────────────────────────────

#[gpui::test]
fn folders_collapse_and_the_tools_collapse_and_expand_all(cx: &mut TestAppContext) {
    let r = open(cx, "large");
    let all = r.read(cx, |v| v.tree_lines().len());
    let dir = r.read(cx, |v| match &v.tree_lines()[0] {
        TreeLine::Dir { key, .. } => key.clone(),
        TreeLine::File { .. } => panic!("folders first"),
    });
    r.click(cx, ids::diff_dir(&dir));
    assert!(r.read(cx, |v| v.tree_lines().len()) < all);
    assert!(r.has_text(cx, "(collapsed)"));
    r.click(cx, ids::diff_dir(&dir));
    assert_eq!(r.read(cx, |v| v.tree_lines().len()), all);
    r.click(cx, ids::DIFF_COLLAPSE_ALL);
    let top = r.read(cx, |v| v.tree_lines().len());
    assert!(top < 10, "only top-level rows: {top}");
    r.click(cx, ids::DIFF_EXPAND_ALL);
    assert_eq!(r.read(cx, |v| v.tree_lines().len()), all);
    assert_eq!(r.read(cx, |v| v.files().len()), LARGE_FILES);
}

#[gpui::test]
fn a_vanished_selection_moves_to_the_first_file_and_reveals_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::DIFF_COLLAPSE_ALL);
    r.update(cx, |v, _, cx| v.select("not/here.rs", cx));
    // A refresh that doesn't carry the selected path re-selects the first file.
    r.mock.touch_diff("my-game", "alpha");
    r.frame(cx);
    let sel = r.selected(cx).expect("a selection");
    assert!(r.read(cx, |v| v.tree_lines().iter().any(|l| matches!(l,
        TreeLine::File { file, .. } if v.files()[*file].path == sel))));
}

// ── Toggles ──────────────────────────────────────────────────────────────────

#[gpui::test]
fn the_mode_toggle_rebuilds_the_rows_and_persists(cx: &mut TestAppContext) {
    let dir = TempDir::new("diff-sbs");
    let state = StateFile::at(dir.0.join("state.json"));
    let r = open_with(cx, mock("normal"), "my-game", "alpha", state.clone());
    r.click(cx, ids::DIFF_INLINE);
    assert!(matches!(r.read(cx, |v| v.rows().clone()), Rows::Inline(_)));
    assert!(r.has_text(cx, "Inline (on)"));
    assert!(!state.load_diff_sbs());
    r.click(cx, ids::DIFF_SBS);
    assert!(matches!(r.read(cx, |v| v.rows().clone()), Rows::Sbs(_)));
    assert!(state.load_diff_sbs());
}

#[gpui::test]
fn the_whitespace_toggle_rereads_everything_and_persists(cx: &mut TestAppContext) {
    let dir = TempDir::new("diff-ws");
    let state = StateFile::at(dir.0.join("state.json"));
    let r = open_with(cx, mock("normal"), "my-game", "alpha", state.clone());
    assert!(r.read(cx, |v| v.hide_ws()));
    assert!(r.read(cx, |v| v.files().iter().all(|f| f.path != WHITESPACE_FILE)));
    let (s, c, f) = (
        r.mock.diff_reads(DiffRead::Summary),
        r.mock.diff_reads(DiffRead::Committed),
        r.mock.diff_reads(DiffRead::File),
    );
    r.click(cx, ids::DIFF_HIDE_WS);
    assert!(!r.read(cx, |v| v.hide_ws()));
    assert!(!state.load_diff_hide_ws());
    assert!(r.mock.diff_reads(DiffRead::Summary) > s);
    assert!(r.mock.diff_reads(DiffRead::Committed) > c);
    assert!(r.mock.diff_reads(DiffRead::File) > f);
    assert!(r.read(cx, |v| v.files().iter().any(|f| f.path == WHITESPACE_FILE)));
    assert!(r.has_text(cx, "Hide whitespace"));
}

// ── Liveness ─────────────────────────────────────────────────────────────────

#[gpui::test]
fn the_tick_rereads_only_when_the_revision_moves(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let base = r.mock.diff_reads(DiffRead::Summary);
    // The first tick has no baseline yet: it re-reads.
    r.tick(cx);
    assert_eq!(r.mock.diff_reads(DiffRead::Summary), base + 1);
    // Nothing moved since: the next ticks read only the revision.
    r.tick(cx);
    r.tick(cx);
    assert_eq!(r.mock.diff_reads(DiffRead::Summary), base + 1);
    assert!(r.mock.diff_reads(DiffRead::Revision) >= 3);
}

#[gpui::test]
fn ticks_never_overlap(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.hold_diff_reads(DiffRead::Revision);
    r.tick(cx);
    r.tick(cx);
    r.tick(cx);
    assert_eq!(r.mock.diff_reads(DiffRead::Revision), 1);
    r.mock.release_diff_reads(DiffRead::Revision);
    r.frame(cx);
    r.tick(cx);
    assert_eq!(r.mock.diff_reads(DiffRead::Revision), 2);
}

#[gpui::test]
fn a_worktree_change_rereads_the_summary_at_once(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let before = r.read(cx, |v| v.files().to_vec());
    let reads = r.mock.diff_reads(DiffRead::Summary);
    for _ in 0..6 {
        r.mock.touch_diff("my-game", "alpha");
        r.frame(cx);
        if r.read(cx, |v| v.files() != before.as_slice()) {
            break;
        }
    }
    assert!(r.mock.diff_reads(DiffRead::Summary) > reads);
    assert!(r.read(cx, |v| v.files() != before.as_slice()));
}

// ── Base ─────────────────────────────────────────────────────────────────────

#[gpui::test]
fn the_picker_applies_a_ref_and_the_label_follows(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::DIFF_BASE_TRIGGER);
    assert!(r.exists(cx, ids::DIFF_BASE_MENU));
    r.click(cx, ids::DIFF_BASE_REF);
    assert_eq!(r.read(cx, |v| v.picker_entry()), Some(Entry::Ref));
    assert!(r.has_text(cx, "Ref to diff against (tip)"));
    // An empty entry does nothing.
    r.click(cx, ids::DIFF_BASE_APPLY);
    assert!(r.read(cx, |v| v.picker_open()));
    r.update(cx, |v, w, cx| v.set_entry_text("develop", w, cx));
    r.click(cx, ids::DIFF_BASE_APPLY);
    assert!(!r.read(cx, |v| v.picker_open()));
    assert!(r.has_text(cx, "vs develop (tip)"));
    assert!(r.mock.action_log().iter().any(|a| a.action
        == Action::SetDiffBase {
            key: "my-game".into(),
            worktree: "alpha".into(),
            base: Some(DiffBase::Ref {
                name: "develop".into()
            }),
        }));
    // Project default clears the override.
    r.click(cx, ids::DIFF_BASE_TRIGGER);
    r.click(cx, ids::DIFF_BASE_DEFAULT);
    assert!(r.has_text(cx, "vs origin/main"));
}

#[gpui::test]
fn a_broken_base_shows_its_error_and_an_empty_list(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::DIFF_BASE_TRIGGER);
    r.click(cx, ids::DIFF_BASE_FORK);
    r.update(cx, |v, w, cx| v.set_entry_text("nope", w, cx));
    r.update(cx, |v, w, cx| v.submit_entry(w, cx));
    assert!(r.has_text(
        cx,
        "Diff base unavailable: fork-point parent 'nope' not found. Pick another base above."
    ));
    assert!(r.read(cx, |v| v.files().is_empty()));
    assert!(r.has_text(cx, "No changes vs nope."));
    assert!(r.has_text(cx, "Select a file to view its diff."));
}

#[gpui::test]
fn upstream_on_main_shows_its_error(cx: &mut TestAppContext) {
    let r = open_with(cx, mock("normal"), "my-game", "main", StateFile::memory());
    r.click(cx, ids::DIFF_BASE_TRIGGER);
    r.click(cx, ids::DIFF_BASE_UPSTREAM);
    assert!(r.has_text(cx, "no upstream is configured for this branch"));
}

#[gpui::test]
fn a_failed_base_change_toasts_and_keeps_the_base(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.fail_next(ActionKind::SetDiffBase);
    r.click(cx, ids::DIFF_BASE_TRIGGER);
    r.click(cx, ids::DIFF_BASE_UPSTREAM);
    let toast = cx
        .read(|cx| crate::toast::shown(cx, Region::Notices))
        .expect("a toast");
    assert_eq!(toast.kind, ToastKind::Error);
    assert!(toast.body.starts_with("Could not change the diff base"));
    assert!(r.has_text(cx, "vs origin/main"));
}

#[gpui::test]
fn an_outside_base_change_refreshes_the_view(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let fut = r
        .mock
        .keitora()
        .diff
        .set_diff_base("my-game", "alpha", Some(DiffBase::Upstream));
    futures::executor::block_on(fut).unwrap();
    r.frame(cx);
    assert!(r.has_text(cx, "vs origin/alpha"));
}

#[gpui::test]
fn escape_steps_back_through_the_picker_before_closing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::DIFF_BASE_TRIGGER);
    r.click(cx, ids::DIFF_BASE_FORK);
    assert!(r.has_text(cx, "Parent branch (fork point)"));
    r.press(cx, "escape");
    assert_eq!(
        r.read(cx, |v| (v.picker_open(), v.picker_entry())),
        (true, None)
    );
    r.press(cx, "escape");
    assert!(!r.read(cx, |v| v.picker_open()));
    assert_eq!(r.closed.get(), 0);
    r.press(cx, "escape");
    assert_eq!(r.closed.get(), 1);
}

#[gpui::test]
fn the_close_button_asks_to_close(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::DIFF_CLOSE);
    assert_eq!(r.closed.get(), 1);
}

// ── Body states ──────────────────────────────────────────────────────────────

#[gpui::test]
fn binary_and_truncated_files_say_so(cx: &mut TestAppContext) {
    let r = open(cx, "large");
    let binary = r.find_file(cx, |f| f.binary);
    r.update(cx, |v, _, cx| v.select(&binary, cx));
    assert!(r.has_text(cx, "Binary file \u{2014} not shown."));
    r.update(cx, |v, _, cx| v.select(TRUNCATED_FILE, cx));
    assert!(r.exists(cx, ids::DIFF_TRUNCATED));
    let renamed = r.read(cx, |v| {
        v.files()
            .iter()
            .find(|f| f.status == DiffStatus::Renamed && f.added == 0 && f.deleted == 0)
            .map(|f| f.path.clone())
    });
    if let Some(p) = renamed {
        r.update(cx, |v, _, cx| v.select(&p, cx));
        assert!(r.has_text(cx, "No textual changes."));
    }
}

#[gpui::test]
fn a_failed_file_read_shows_its_error(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let first = r.selected(cx).unwrap();
    let other = r.find_file(cx, |f| f.path != first && !f.binary);
    r.mock.fail_next_diff_read(DiffRead::File);
    r.click(cx, ids::diff_file(&other));
    assert!(r.has_text(cx, "injected failure"));
}

// ── Lifetime ─────────────────────────────────────────────────────────────────

#[gpui::test]
fn closing_the_window_releases_the_watcher(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert_eq!(r.mock.diff_watchers("my-game", "alpha"), 1);
    let Rig {
        handle,
        view,
        mock,
        _sub,
        ..
    } = r;
    drop(view);
    drop(_sub);
    cx.update_window(handle, |_, w, _| w.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(mock.diff_watchers("my-game", "alpha"), 0);
}

// ── Review fixes ─────────────────────────────────────────────────────────────

#[gpui::test]
fn a_second_click_on_the_trigger_closes_the_menu(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::DIFF_BASE_TRIGGER);
    assert!(r.read(cx, |v| v.picker_open()));
    r.click(cx, ids::DIFF_BASE_TRIGGER);
    assert!(!r.read(cx, |v| v.picker_open()));
}

#[gpui::test]
fn an_older_summary_never_replaces_a_newer_one(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let rows = r.read(cx, |v| v.files().to_vec());
    let older = rows[..1].to_vec();
    r.update(cx, |v, _, cx| {
        let gen = v.generation();
        let newer = v.next_ticket();
        let stale = newer - 1;
        v.apply_summary(gen, newer, Ok(rows.clone()), None, cx);
        v.apply_summary(gen, stale, Ok(older.clone()), None, cx);
    });
    assert_eq!(r.read(cx, |v| v.files().len()), rows.len());
}

#[gpui::test]
fn a_failed_summary_clears_scanning(cx: &mut TestAppContext) {
    let m = mock("normal");
    m.fail_next_diff_read(DiffRead::Summary);
    let r = open_with(cx, m, "my-game", "alpha", StateFile::memory());
    assert!(!r.read(cx, |v| v.scanning()));
    assert!(!r.has_text(cx, "scanning\u{2026}"));
}

#[gpui::test]
fn a_base_change_refreshes_once(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (b, s) = (
        r.mock.diff_reads(DiffRead::Base),
        r.mock.diff_reads(DiffRead::Summary),
    );
    r.click(cx, ids::DIFF_BASE_TRIGGER);
    r.click(cx, ids::DIFF_BASE_UPSTREAM);
    assert_eq!(r.mock.diff_reads(DiffRead::Base), b + 1);
    assert_eq!(r.mock.diff_reads(DiffRead::Summary), s + 1);
}

#[gpui::test]
fn the_truncated_banner_leaves_with_its_file(cx: &mut TestAppContext) {
    let r = open(cx, "large");
    r.update(cx, |v, _, cx| v.select(TRUNCATED_FILE, cx));
    assert!(r.exists(cx, ids::DIFF_TRUNCATED));
    r.update(cx, |v, w, cx| {
        v.choose_base(
            Some(DiffBase::Ref {
                name: "gone".into(),
            }),
            w,
            cx,
        )
    });
    assert!(r.has_text(cx, "Select a file to view its diff."));
    assert!(!r.exists(cx, ids::DIFF_TRUNCATED));
}
