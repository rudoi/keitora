//! Headless tests for the perf overlay under a bare root view (drawn cached, as the shell
//! draws it), on the mock backend with its script driver on the test executor, a manual
//! mock clock, and the overlay's perf lease.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::perf_overlay::view::{PerfSort, PerfSortDir, PerfSortKey};
use gpui::{size, AnyWindowHandle, Bounds, Point, TestAppContext, WindowBounds, WindowOptions};
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{div, px, App, AppContext, Context, Entity, Render, Subscription, Window};
use keitora_demo::{Action, Demo, SCRIPT_STEP};
use keitora_surfaces::perf::{PerfRowKind, PerfSnapshot};
use keitora_surfaces::{Keitora, ManualTimer, Timer};

use super::{PerfOverlay, PerfOverlayEvent};
use crate::ids;

struct Host {
    overlay: Option<(Entity<PerfOverlay>, Subscription)>,
    events: Rc<RefCell<Vec<PerfOverlayEvent>>>,
    keitora: Keitora,
}

impl Host {
    fn open(&mut self, cx: &mut Context<Self>) {
        let keitora = self.keitora.clone();
        let overlay = cx.new(|cx| PerfOverlay::new(keitora, cx));
        let sink = self.events.clone();
        let sub = cx.subscribe(&overlay, move |_, _, ev: &PerfOverlayEvent, _| {
            sink.borrow_mut().push(ev.clone())
        });
        self.overlay = Some((overlay, sub));
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.overlay = None;
        cx.notify();
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().relative().children(
            self.overlay
                .as_ref()
                .map(|(o, _)| o.clone().cached(super::cached_style())),
        )
    }
}

struct Rig {
    handle: AnyWindowHandle,
    host: Entity<Host>,
    mock: Demo,
    timer: ManualTimer,
}

fn open(cx: &mut TestAppContext) -> Rig {
    cx.update(gpui_kit::init);
    let timer = ManualTimer::new();
    let mock = Demo::named("normal", Arc::new(timer.clone())).unwrap();
    let keitora = mock.keitora();
    let driver: Arc<dyn Timer> = Arc::new(timer.clone());
    cx.background_executor.spawn(mock.scripts(driver)).detach();
    let (handle, host) = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(1000.), px(900.)),
                })),
                ..Default::default()
            },
            cx,
            |_, cx| {
                cx.new(|_| Host {
                    overlay: None,
                    events: Rc::default(),
                    keitora,
                })
            },
        )
        .unwrap()
    });
    cx.run_until_parked();
    Rig {
        handle,
        host,
        mock,
        timer,
    }
}

impl Rig {
    fn win<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let r = cx
            .update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        r
    }

    /// A plain frame of the dirty views only (no refresh), as the platform draws.
    fn draw(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn open_overlay(&self, cx: &mut TestAppContext) {
        cx.update(|cx| self.host.update(cx, |h, cx| h.open(cx)));
        cx.run_until_parked();
    }

    fn close_overlay(&self, cx: &mut TestAppContext) {
        cx.update(|cx| self.host.update(cx, |h, cx| h.close(cx)));
        cx.run_until_parked();
    }

    fn overlay(&self, cx: &mut TestAppContext) -> Entity<PerfOverlay> {
        cx.read(|cx| self.host.read(cx).overlay.as_ref().unwrap().0.clone())
    }

    fn events(&self, cx: &mut TestAppContext) -> Vec<PerfOverlayEvent> {
        cx.read(|cx| self.host.read(cx).events.borrow().clone())
    }

    /// Run `n` script steps on the driver's clock (250 ms each).
    fn steps(&self, cx: &mut TestAppContext, n: u32) {
        for _ in 0..n {
            self.timer.advance(SCRIPT_STEP);
            cx.run_until_parked();
        }
    }

    /// Open, and let the first sample (1 s after the subscribe) land.
    fn open_sampled(&self, cx: &mut TestAppContext) {
        self.open_overlay(cx);
        self.steps(cx, 4);
        let overlay = self.overlay(cx);
        assert!(cx.read(|cx| overlay.read(cx).snapshot().is_some()));
    }

    fn snapshot(&self, cx: &mut TestAppContext) -> PerfSnapshot {
        let overlay = self.overlay(cx);
        cx.read(|cx| overlay.read(cx).snapshot().cloned().unwrap())
    }

    fn texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.win(cx, |w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_string())
                .collect()
        })
    }

    /// The first text drawn under `id`.
    fn text_of(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> String {
        let id = id.into();
        self.win(cx, |w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .find(|t| t.path().contains(&id))
                .map(|t| t.text().to_string())
                .unwrap_or_default()
        })
    }

    fn exists(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> bool {
        let id = id.into();
        self.win(cx, |w, _| w.try_find(id).is_some())
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        self.win(cx, |w, cx| w.click(id, cx));
    }

    fn top_of(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> f32 {
        let id = id.into();
        self.win(cx, |w, _| f32::from(w.find(id).bounds().origin.y))
    }

    fn sort(&self, cx: &mut TestAppContext) -> PerfSort {
        let overlay = self.overlay(cx);
        cx.read(|cx| overlay.read(cx).sort())
    }

    fn perf_calls(&self) -> Vec<Action> {
        self.mock
            .action_log()
            .into_iter()
            .map(|a| a.action)
            .filter(|a| matches!(a, Action::PerfWatch | Action::PerfRelease))
            .collect()
    }

    /// The project row keys, top to bottom as drawn.
    fn project_order(&self, cx: &mut TestAppContext) -> Vec<String> {
        let snap = self.snapshot(cx);
        let mut keys: Vec<(f32, String)> = snap
            .rows
            .iter()
            .filter(|r| r.kind == PerfRowKind::Project)
            .map(|r| (self.top_of(cx, ids::perf_row(&r.key)), r.key.clone()))
            .collect();
        keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        keys.into_iter().map(|(_, k)| k).collect()
    }
}

/// Until the first sample the body says `Sampling…`; a sample 1 s after opening brings
/// the machine stats, the project rows and the pinned rows.
#[gpui::test]
fn samples_then_rows(cx: &mut TestAppContext) {
    let r = open(cx);
    r.open_overlay(cx);
    let texts = r.texts(cx);
    assert!(texts.iter().any(|t| t == "Performance"), "{texts:?}");
    assert!(texts.iter().any(|t| t == "Sampling…"), "{texts:?}");
    r.steps(cx, 3);
    assert!(
        r.texts(cx).iter().any(|t| t == "Sampling…"),
        "not yet at 750 ms"
    );
    r.steps(cx, 1);
    let texts = r.texts(cx);
    assert!(!texts.iter().any(|t| t == "Sampling…"), "{texts:?}");
    for label in ["Keitora", "herdr", "Other", "CPU", "Mem", "IO", "Name"] {
        assert!(
            texts.iter().any(|t| t.starts_with(label)),
            "{label}: {texts:?}"
        );
    }
    assert!(r.exists(cx, ids::perf_row("project:my-game")));
    assert!(r.exists(cx, ids::perf_focus("worktree:my-game/main")));
}

/// The overlay holds a lease while it is open: one watch on open, held without renewal
/// while it samples, released on close; a close then reopen logs watch, release, watch.
/// Once closed, the script driver is idle and no timer is left on either clock.
#[gpui::test]
fn the_overlay_holds_a_lease_while_it_is_open(cx: &mut TestAppContext) {
    let r = open(cx);
    r.open_overlay(cx);
    assert_eq!(r.perf_calls(), [Action::PerfWatch]);
    // Held well past the old 10 s lease, it keeps sampling with no renewal.
    r.steps(cx, 60);
    assert!(r.mock.scripts_active());
    assert_eq!(r.perf_calls(), [Action::PerfWatch]);
    r.close_overlay(cx);
    r.open_overlay(cx);
    assert_eq!(
        r.perf_calls(),
        [Action::PerfWatch, Action::PerfRelease, Action::PerfWatch],
        "open, close, reopen"
    );
    r.close_overlay(cx);
    assert_eq!(r.perf_calls().last(), Some(&Action::PerfRelease));
    assert!(!r.mock.scripts_active());
    // The driver finishes the step it was waiting on, then waits on its channel.
    r.steps(cx, 1);
    assert_eq!(
        r.timer.pending(),
        0,
        "the script driver waits on its channel"
    );
    cx.run_until_parked();
    assert!(
        !cx.dispatcher.scheduler().has_pending_tasks(),
        "no GPUI timer is left"
    );
}

/// The same column flips direction; a new column starts descending, Name ascending;
/// the drawn order follows, and the active header carries its arrow.
#[gpui::test]
fn sort_flips_and_new_keys_start_at_their_direction(cx: &mut TestAppContext) {
    let r = open(cx);
    r.open_sampled(cx);
    let desc = |key| PerfSort {
        key,
        dir: PerfSortDir::Desc,
    };
    let asc = |key| PerfSort {
        key,
        dir: PerfSortDir::Asc,
    };
    assert_eq!(r.sort(cx), desc(PerfSortKey::Cpu));
    assert_eq!(r.text_of(cx, ids::perf_sort("cpu")), "CPU ▼");
    let by_cpu = r.project_order(cx);
    r.click(cx, ids::perf_sort("cpu"));
    assert_eq!(r.sort(cx), asc(PerfSortKey::Cpu));
    assert_eq!(r.text_of(cx, ids::perf_sort("cpu")), "CPU ▲");
    let mut flipped = by_cpu.clone();
    flipped.reverse();
    assert_eq!(r.project_order(cx), flipped);
    r.click(cx, ids::perf_sort("name"));
    assert_eq!(r.sort(cx), asc(PerfSortKey::Name));
    assert_eq!(r.text_of(cx, ids::perf_sort("cpu")), "CPU");
    let names = r.project_order(cx);
    let mut sorted = names.clone();
    sorted.sort_by_key(|k| k.to_lowercase());
    assert_eq!(names, sorted);
    r.click(cx, ids::perf_sort("mem"));
    assert_eq!(r.sort(cx), desc(PerfSortKey::Mem));
    r.click(cx, ids::perf_sort("io"));
    assert_eq!(r.sort(cx), desc(PerfSortKey::Io));
}

/// Collapsing a project hides its worktree rows and shows their count; expanding brings
/// them back.
#[gpui::test]
fn a_collapsed_project_shows_its_count(cx: &mut TestAppContext) {
    let r = open(cx);
    r.open_sampled(cx);
    let snap = r.snapshot(cx);
    let worktrees = snap
        .rows
        .iter()
        .filter(|w| w.kind == PerfRowKind::Worktree && w.project.as_deref() == Some("my-game"))
        .count();
    assert!(worktrees > 1);
    let key = "project:my-game";
    assert!(!r.exists(cx, ids::perf_count(key)), "open: no count");
    assert_eq!(r.text_of(cx, ids::perf_chevron(key)), "Collapse my-game");
    r.click(cx, ids::perf_chevron(key));
    assert_eq!(r.text_of(cx, ids::perf_count(key)), worktrees.to_string());
    assert_eq!(r.text_of(cx, ids::perf_chevron(key)), "Expand my-game");
    assert!(!r.exists(cx, ids::perf_focus("worktree:my-game/main")));
    r.click(cx, ids::perf_chevron(key));
    assert!(r.exists(cx, ids::perf_focus("worktree:my-game/main")));
    assert!(!r.exists(cx, ids::perf_count(key)));
}

/// A worktree's chevron shows its processes (pid, `inferred` badge); Other's shows its
/// top processes. Keitora and herdr have no chevron.
#[gpui::test]
fn worktree_and_other_rows_expand_to_processes(cx: &mut TestAppContext) {
    let r = open(cx);
    r.open_sampled(cx);
    let snap = r.snapshot(cx);
    let row = snap
        .rows
        .iter()
        .find(|w| w.kind == PerfRowKind::Worktree && w.inferred_count > 0)
        .unwrap()
        .clone();
    let name = row.worktree.clone().unwrap();
    assert_eq!(
        r.text_of(cx, ids::perf_chevron(&row.key)),
        format!("Show processes for {name}")
    );
    assert!(!r.texts(cx).iter().any(|t| t == "inferred"));
    r.click(cx, ids::perf_chevron(&row.key));
    assert_eq!(
        r.text_of(cx, ids::perf_chevron(&row.key)),
        format!("Hide processes for {name}")
    );
    let texts = r.texts(cx);
    assert!(texts.iter().any(|t| t == "inferred"), "{texts:?}");
    for p in &row.top_procs {
        assert!(r.exists(cx, ids::perf_proc(&row.key, &p.pid.to_string())));
        assert!(texts.contains(&p.pid.to_string()), "{texts:?}");
    }
    assert!(!r.exists(cx, ids::perf_chevron("keitora")));
    assert!(!r.exists(cx, ids::perf_chevron("herdr")));
    assert_eq!(
        r.text_of(cx, ids::perf_chevron("other")),
        "Show top processes"
    );
    r.click(cx, ids::perf_chevron("other"));
    let texts = r.texts(cx);
    for p in ["system", "browser", "indexer"] {
        assert!(texts.iter().any(|t| t == p), "{p}: {texts:?}");
    }
    assert_eq!(
        r.text_of(cx, ids::perf_chevron("other")),
        "Hide top processes"
    );
}

/// A worktree name asks to focus its Session by resolved project and worktree name; the
/// close button asks to close. The overlay itself stays open either way (the shell
/// decides).
#[gpui::test]
fn the_name_and_close_buttons_emit_their_events(cx: &mut TestAppContext) {
    let r = open(cx);
    r.open_sampled(cx);
    r.click(cx, ids::perf_focus("worktree:proj-core/alpha"));
    r.click(cx, ids::PERF_CLOSE);
    assert_eq!(
        r.events(cx),
        [
            PerfOverlayEvent::FocusSession {
                project: "proj-core".into(),
                worktree: "alpha".into(),
            },
            PerfOverlayEvent::Close,
        ]
    );
    assert!(r.exists(cx, ids::PERF_OVERLAY));
}

/// The overlay re-renders once per sample, and nothing else re-renders it.
#[gpui::test]
fn the_overlay_re_renders_once_per_sample(cx: &mut TestAppContext) {
    let r = open(cx);
    r.open_sampled(cx);
    r.draw(cx);
    let overlay = r.overlay(cx);
    let renders = |cx: &mut TestAppContext| cx.read(|cx| overlay.read(cx).renders());
    let before = renders(cx);
    // Between samples nothing changes.
    r.steps(cx, 7);
    r.draw(cx);
    assert_eq!(renders(cx), before);
    r.steps(cx, 1);
    r.draw(cx);
    assert_eq!(renders(cx), before + 1);
}

/// The overlay exists only while open, so a reopen starts from the default sort with
/// every project open and no processes shown.
#[gpui::test]
fn reopening_resets_sort_and_expansion(cx: &mut TestAppContext) {
    let r = open(cx);
    r.open_sampled(cx);
    r.click(cx, ids::perf_sort("name"));
    r.click(cx, ids::perf_chevron("project:my-game"));
    r.click(cx, ids::perf_chevron("other"));
    assert!(r.exists(cx, ids::perf_count("project:my-game")));
    r.close_overlay(cx);
    r.open_sampled(cx);
    assert_eq!(r.sort(cx), crate::perf_overlay::view::DEFAULT_PERF_SORT);
    assert!(!r.exists(cx, ids::perf_count("project:my-game")));
    assert_eq!(
        r.text_of(cx, ids::perf_chevron("other")),
        "Show top processes"
    );
}

/// A close releases its lease at once, so a reopen never shows the previous hold's
/// samples (rows and sparklines): the cache is empty until the next sample.
#[gpui::test]
fn a_reopen_never_shows_the_previous_holds_samples(cx: &mut TestAppContext) {
    let r = open(cx);
    r.open_sampled(cx);
    r.close_overlay(cx);
    r.open_overlay(cx);
    let overlay = r.overlay(cx);
    assert!(
        cx.read(|cx| overlay.read(cx).snapshot().is_none()),
        "the cache is empty until the next sample"
    );
    r.steps(cx, 4);
    assert!(cx.read(|cx| overlay.read(cx).snapshot().is_some()));
}
