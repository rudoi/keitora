//! `perf board`: what the board costs, measured in the shown window on the mock's
//! board (the `large` scenario's is 200 tasks over 12 worktrees). The mock does not
//! tick, so only the run moves the board.
//!
//! - **Startup:** process creation to the first frame that shows the loaded board, and
//!   the memory then and after a settle.
//! - **`TasksChanged`:** `UPDATES` task changes through the backend (a card released to
//!   Open, then dispatched back to its worktree), each read and applied to the store
//!   as the event pump does, then drawn, timed apart. Each update counts the rows that
//!   re-rendered, split into rows that changed, rows that moved (GPUI's view cache keys
//!   on bounds) and rows that did neither, which should be 0.
//! - **Drag:** an Open card lifted and swept up and down the rows area (clear of the
//!   auto-scroll bands): the frame deltas with one pointer move a frame, then each move's
//!   event and draw timed apart, with the rows each re-rendered. GPUI refreshes the
//!   whole window on every pointer move of a drag, so every row and lane re-renders; the
//!   same sweep is drawn again with the board retargeted directly (no pointer event) to
//!   show what a move would cost with only the board's own notifications.
//! - **Dispatch menu:** a card's "Dispatch to…" menu opened and drawn, then closed.
//! - **Tag filter:** the filter opened, then keys typed into its search field, each
//!   dispatched and drawn.
//!
//! The report goes to stdout, and as JSON to `--perf-out` (no paths or names in it); then
//! the app quits.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::executor::block_on;
use gpui_kit::{AnyWindowHandle, App, AppContext, AsyncApp, Entity, Keystroke, Window};
use keitora_app::harness::rail::drop::VSpan;
use keitora_demo::Demo;
use keitora_surfaces::tasks::{TaskStatus, TaskWithDeps};
use serde_json::{json, Value};

use crate::live_perf::{memory_json, ms_f64, stats_json};
use crate::perf::{frame_stats, sweep, FRAMES};
use crate::scripted::input_move;
use keitora_app::boot::{Scenario, ScenarioCtx, TickPolicy};
use keitora_app::harness::board::drop::{DropGeometry, Rect};
use keitora_app::harness::board::BoardView;
use keitora_app::harness::drag::AUTOSCROLL_ZONE;
use keitora_app::harness::focus::FocusShell;
use keitora_app::harness::proc_stats;
use keitora_app::harness::rail::RailView;
use keitora_app::harness::startup_phases;

/// Task changes timed.
pub const UPDATES: usize = 120;
/// Menu opens timed.
pub const MENU_SAMPLES: usize = 30;
/// Filter opens timed.
pub const FILTER_OPENS: usize = 10;
/// Times the filter's key sequence is typed.
pub const FILTER_CYCLES: usize = 6;
/// Frames timed for each kind of redraw in the breakdown.
pub const REDRAW_SAMPLES: usize = 60;
/// Settling time between the first frame and the measurements.
pub const SETTLE: Duration = Duration::from_millis(1500);

/// How a board perf run goes.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardPerfRun {
    pub scenario: String,
    pub reduced_motion: bool,
    pub out: Option<PathBuf>,
}

impl Scenario for BoardPerfRun {
    fn unthrottled(&self) -> bool {
        true
    }

    fn init(&self, cx: &mut App) {
        crate::platform_frames::record(cx);
    }

    /// The board's perf run moves the board itself; nothing ticks under it.
    fn ticks(&self) -> TickPolicy {
        TickPolicy::Off
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        let Some(shell) = ctx.shell else { return };
        let run = BoardPerfRun {
            reduced_motion: ctx.reduced_motion,
            ..self.clone()
        };
        let (handle, mock) = (ctx.window, ctx.demo);
        RailView::when_loaded(&ctx.rail, cx, move |cx| start(handle, shell, mock, run, cx));
    }
}

/// Cards that can go to Open and back: open, assigned and not blocked. Returns each
/// with its worktree.
pub fn movable(tasks: &[TaskWithDeps]) -> Vec<(i64, String)> {
    tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Open && t.blocked_by.is_empty())
        .filter_map(|t| Some((t.id, t.assigned_to.clone()?)))
        .collect()
}

/// The `i`th update: odd ones dispatch back what the even one before released.
pub fn update_step(moves: &[(i64, String)], i: usize) -> Option<(bool, i64, &str)> {
    let (id, wt) = moves.get((i / 2) % moves.len().max(1))?;
    Some((i.is_multiple_of(2), *id, wt.as_str()))
}

/// The rows laid out somewhere else than before: each whose span changed, and every one
/// when the rows area moved sideways (the Open lane changed width).
pub fn moved_rows(
    before: &[(String, VSpan)],
    before_view: Option<Rect>,
    after: &[(String, VSpan)],
    after_view: Option<Rect>,
) -> BTreeSet<String> {
    let sideways = match (before_view, after_view) {
        (Some(a), Some(b)) => a.left != b.left || a.right != b.right,
        _ => before_view != after_view,
    };
    let was: BTreeMap<&str, VSpan> = before.iter().map(|(k, s)| (k.as_str(), *s)).collect();
    after
        .iter()
        .filter(|(k, s)| sideways || was.get(k.as_str()) != Some(s))
        .map(|(k, _)| k.clone())
        .collect()
}

/// The keys typed into the filter's search: a tag's name, then erased.
pub fn filter_keys(cycles: usize) -> Vec<&'static str> {
    let word = ["b", "u", "i", "l", "d"];
    let mut out = Vec::with_capacity(cycles * word.len() * 2);
    for _ in 0..cycles {
        out.extend(word);
        out.extend(std::iter::repeat_n("backspace", word.len()));
    }
    out
}

/// What one `TasksChanged` update re-rendered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateRecord {
    pub rendered: usize,
    pub changed: usize,
    pub moved: usize,
    /// Rows that re-rendered without changing or moving.
    pub untouched_rendered: usize,
    pub open_lane_rendered: bool,
}

/// Account one update: the rows rendered, against the rows changed and moved.
pub fn account(
    rendered: &BTreeSet<String>,
    changed: &BTreeSet<String>,
    moved: &BTreeSet<String>,
    open_lane_rendered: bool,
) -> UpdateRecord {
    UpdateRecord {
        rendered: rendered.len(),
        changed: changed.len(),
        moved: moved.difference(changed).count(),
        untouched_rendered: rendered
            .iter()
            .filter(|k| !changed.contains(*k) && !moved.contains(*k))
            .count(),
        open_lane_rendered,
    }
}

fn mean(xs: impl Iterator<Item = usize>) -> f64 {
    let (n, sum) = xs.fold((0usize, 0usize), |(n, s), x| (n + 1, s + x));
    ((sum as f64 / n.max(1) as f64) * 100.0).round() / 100.0
}

/// A summary of the updates' accounting.
pub fn records_json(recs: &[UpdateRecord]) -> Value {
    json!({
        "rows_rendered_mean": mean(recs.iter().map(|r| r.rendered)),
        "rows_changed_mean": mean(recs.iter().map(|r| r.changed)),
        "rows_moved_only_mean": mean(recs.iter().map(|r| r.moved)),
        "untouched_rows_rendered_total": recs.iter().map(|r| r.untouched_rendered).sum::<usize>(),
        "updates_with_open_lane_rendered": recs.iter().filter(|r| r.open_lane_rendered).count(),
    })
}

type Report = Rc<RefCell<serde_json::Map<String, Value>>>;

fn set(r: &Report, k: &str, v: Value) {
    r.borrow_mut().insert(k.to_string(), v);
}

/// Every row's render count, by key.
fn row_renders(board: &Entity<BoardView>, cx: &App) -> BTreeMap<String, u64> {
    let b = board.read(cx);
    b.store()
        .rows()
        .iter()
        .filter_map(|r| Some((r.key.to_string(), b.row(&r.key)?.read(cx).renders())))
        .collect()
}

fn lane_renders(board: &Entity<BoardView>, cx: &App) -> u64 {
    board.read(cx).open_lane().read(cx).renders()
}

fn rendered_since(before: &BTreeMap<String, u64>, now: &BTreeMap<String, u64>) -> BTreeSet<String> {
    now.iter()
        .filter(|(k, n)| before.get(*k).is_none_or(|b| *n > b))
        .map(|(k, _)| k.clone())
        .collect()
}

fn budget(window: &Window, cx: &App) -> Duration {
    crate::perf::refresh_interval(window, cx).0
}

/// Start the run once the rail has loaded: wait for the loaded board's first frame.
pub fn start(
    handle: AnyWindowHandle,
    shell: Entity<FocusShell>,
    mock: Demo,
    run: BoardPerfRun,
    cx: &mut App,
) {
    let board = shell.update(cx, |s, cx| s.ensure_board(cx));
    let report: Report = Rc::new(RefCell::new(serde_json::Map::new()));
    set(
        &report,
        "rail_loaded_ms",
        json!(proc_stats::since_start().map(ms_f64)),
    );
    let _ = handle.update(cx, move |_, window, cx| {
        poll_loaded(handle, board, mock, run, report, window, cx)
    });
}

/// Check every frame for the loaded board; two frames on, the one that drew it has
/// presented (the rail's startup rule, so the two first frames compare).
fn poll_loaded(
    handle: AnyWindowHandle,
    board: Entity<BoardView>,
    mock: Demo,
    run: BoardPerfRun,
    report: Report,
    window: &mut Window,
    cx: &mut App,
) {
    if board.read(cx).loaded() {
        let loaded = proc_stats::since_start();
        startup_phases::stamp_at("loaded", loaded);
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, cx| {
                first_frame(handle, board, mock, run, report, loaded, cx)
            });
        });
    } else {
        window.on_next_frame(move |window, cx| {
            poll_loaded(handle, board, mock, run, report, window, cx)
        });
    }
}

/// The loaded board's first frame has presented: the startup numbers, then the run.
fn first_frame(
    handle: AnyWindowHandle,
    board: Entity<BoardView>,
    mock: Demo,
    run: BoardPerfRun,
    report: Report,
    loaded: Option<Duration>,
    cx: &mut App,
) {
    let first = proc_stats::since_start();
    startup_phases::stamp_at("first_frame", first);
    set(
        &report,
        "startup",
        json!({
            "loaded_ms": loaded.map(ms_f64),
            "first_frame_ms": first.map(ms_f64),
            "phases": startup_phases::json(),
        }),
    );
    set(
        &report,
        "memory_after_load",
        memory_json(proc_stats::memory()),
    );
    let s = board.read(cx).store();
    set(
        &report,
        "board",
        json!({
            "tasks": s.tasks().len(),
            "rows": s.rows().len(),
            "open_cards": s.open_lane().map_or(0, |l| l.cards.len()),
            "row_cards": s.rows().iter().map(|r| r.cards.len()).sum::<usize>(),
        }),
    );
    cx.spawn(async move |cx| measure(handle, board, mock, run, report, cx).await)
        .detach();
}

async fn measure(
    handle: AnyWindowHandle,
    board: Entity<BoardView>,
    mock: Demo,
    run: BoardPerfRun,
    report: Report,
    cx: &mut AsyncApp,
) {
    cx.background_executor().timer(SETTLE).await;
    set(
        &report,
        "memory_after_settle",
        memory_json(proc_stats::memory()),
    );
    redraws(handle, &board, &report, cx);
    tasks_changed(handle, &board, &mock, &report, cx);
    // Let the backend's events (the rail's and the board's re-reads) land.
    cx.background_executor()
        .timer(Duration::from_millis(500))
        .await;
    if let Err(e) = drag(handle, &board, &report, cx).await {
        set(&report, "drag", json!({ "error": e }));
    }
    cx.background_executor()
        .timer(Duration::from_millis(300))
        .await;
    dispatch_menu(handle, &board, &report, cx);
    filter(handle, &board, &report, cx);
    cx.update(|cx| finish(&run, &report, cx));
}

fn finish(run: &BoardPerfRun, report: &Report, cx: &mut App) {
    let mut body = report.borrow().clone();
    body.insert("scenario".into(), json!(run.scenario));
    body.insert("reduced_motion".into(), json!(run.reduced_motion));
    let report = Value::Object(body);
    let text = serde_json::to_string_pretty(&report).unwrap_or_default();
    println!("keitora-harness: board perf\n{text}");
    if let Some(path) = &run.out {
        crate::perf::emit_report(path, &report);
    }
    cx.quit();
}

/// What a frame costs by what re-renders in it: nothing but the root views (the shell
/// and the board's root), one row, the Open lane, and the whole window (a refresh, as
/// every pointer move of a drag makes).
fn redraws(handle: AnyWindowHandle, board: &Entity<BoardView>, report: &Report, cx: &mut AsyncApp) {
    let _ = cx.update_window(handle, |_, window, cx| {
        window.draw(cx).clear(cx);
        let row = {
            let b = board.read(cx);
            b.store()
                .rows()
                .first()
                .and_then(|r| b.row(&r.key).cloned())
        };
        let lane = board.read(cx).open_lane().clone();
        let time = |window: &mut Window, cx: &mut App, dirty: &dyn Fn(&mut Window, &mut App)| {
            (0..REDRAW_SAMPLES)
                .map(|_| {
                    let t = Instant::now();
                    dirty(window, cx);
                    window.draw(cx).clear(cx);
                    t.elapsed()
                })
                .collect::<Vec<_>>()
        };
        let roots = time(window, cx, &|_, cx| board.update(cx, |_, cx| cx.notify()));
        let one_row = time(window, cx, &|_, cx| {
            if let Some(r) = &row {
                r.update(cx, |_, cx| cx.notify());
            }
        });
        let open = time(window, cx, &|_, cx| lane.update(cx, |_, cx| cx.notify()));
        let full = time(window, cx, &|w, _| w.refresh());
        let b = budget(window, cx);
        set(
            report,
            "redraw_breakdown",
            json!({
                "roots_only": stats_json(frame_stats(&roots, b)),
                "one_row": stats_json(frame_stats(&one_row, b)),
                "open_lane": stats_json(frame_stats(&open, b)),
                "whole_window": stats_json(frame_stats(&full, b)),
            }),
        );
    });
}

/// `UPDATES` task changes, each read, applied and drawn.
fn tasks_changed(
    handle: AnyWindowHandle,
    board: &Entity<BoardView>,
    mock: &Demo,
    report: &Report,
    cx: &mut AsyncApp,
) {
    let _ = cx.update_window(handle, |_, window, cx| {
        window.draw(cx).clear(cx);
        let moves = movable(board.read(cx).store().tasks());
        let (mut reads, mut applies, mut draws) = (Vec::new(), Vec::new(), Vec::new());
        let (mut recs, mut failed) = (Vec::new(), 0usize);
        for i in 0..UPDATES {
            let Some((release, id, wt)) = update_step(&moves, i) else {
                break;
            };
            let r = if release {
                block_on(mock.keitora().tasks.task_release(id))
            } else {
                block_on(mock.keitora().tasks.dispatch_apply(wt, id)).map(|_| ())
            };
            if r.is_err() {
                failed += 1;
            }
            let (spans, view, rows, lane) = (
                board.read(cx).row_spans(),
                board.read(cx).geometry().rows_view,
                row_renders(board, cx),
                lane_renders(board, cx),
            );
            let t = Instant::now();
            let snap = block_on(mock.keitora().tasks.board_snapshot());
            reads.push(t.elapsed());
            let Ok(snap) = snap else {
                failed += 1;
                continue;
            };
            let t = Instant::now();
            let ch = board.update(cx, |b, cx| b.apply_snapshot_now(snap, cx));
            applies.push(t.elapsed());
            let t = Instant::now();
            window.draw(cx).clear(cx);
            draws.push(t.elapsed());
            let after = (
                board.read(cx).row_spans(),
                board.read(cx).geometry().rows_view,
            );
            let moved = moved_rows(&spans, view, &after.0, after.1);
            let rendered = rendered_since(&rows, &row_renders(board, cx));
            recs.push(account(
                &rendered,
                &ch.rows,
                &moved,
                lane_renders(board, cx) > lane,
            ));
        }
        let b = budget(window, cx);
        set(
            report,
            "tasks_changed",
            json!({
                "updates": recs.len(),
                "failed": failed,
                "movable_cards": moves.len(),
                "read": stats_json(frame_stats(&reads, b)),
                "store": stats_json(frame_stats(&applies, b)),
                "draw": stats_json(frame_stats(&draws, b)),
                "rows": records_json(&recs),
            }),
        );
    });
}

/// Where the run lifts the first Open card: its title, under the lane's 40 px header,
/// the body's border and the card's head row.
fn lift_point(g: &DropGeometry) -> Option<(f32, f32)> {
    g.open.map(|o| (o.left + 40.0, o.top + 78.0))
}

/// The sweep's x and ys over the rows area, clear of its auto-scroll bands.
fn drag_path(g: &DropGeometry) -> Option<(f32, Vec<f32>)> {
    let r = g.rows_view?;
    let pad = AUTOSCROLL_ZONE + 8.0;
    (r.bottom - r.top > 2.0 * pad + 20.0).then(|| {
        (
            r.left + 300.0,
            sweep(r.top + pad, r.bottom - pad, 7.0, FRAMES),
        )
    })
}

fn press_and_lift(window: &mut Window, cx: &mut App, at: (f32, f32)) -> bool {
    use gpui_kit::{point, px, Modifiers, MouseButton, MouseDownEvent, PlatformInput};
    let p = point(px(at.0), px(at.1));
    window.dispatch_event(input_move(p, false), cx);
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: p,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    window.draw(cx).clear(cx);
    window.dispatch_event(input_move(point(px(at.0), px(at.1 + 6.0)), true), cx);
    window.draw(cx).clear(cx);
    cx.has_active_drag()
}

fn move_to(window: &mut Window, cx: &mut App, x: f32, y: f32) {
    use gpui_kit::{point, px};
    window.dispatch_event(input_move(point(px(x), px(y)), true), cx);
}

/// End the drag without a drop: GPUI's drag goes, and the board's next render puts the
/// card back (the platform-ended path).
fn cancel(window: &mut Window, cx: &mut App) {
    if cx.has_active_drag() {
        cx.stop_active_drag(window);
    }
    window.draw(cx).clear(cx);
    window.draw(cx).clear(cx);
}

struct Sweep {
    x: f32,
    path: Vec<f32>,
    step: usize,
    last: Option<Instant>,
    deltas: Vec<Duration>,
    done: Option<futures::channel::oneshot::Sender<Vec<Duration>>>,
}

fn sweep_frame(s: Rc<RefCell<Sweep>>, window: &mut Window, cx: &mut App) {
    let now = Instant::now();
    let next = {
        let mut st = s.borrow_mut();
        if let Some(last) = st.last {
            st.deltas.push(now - last);
        }
        st.last = Some(now);
        let y = st.path.get(st.step).copied();
        st.step += 1;
        y.map(|y| (st.x, y))
    };
    match next {
        Some((x, y)) => {
            move_to(window, cx, x, y);
            let s = s.clone();
            window.on_next_frame(move |w, cx| sweep_frame(s, w, cx));
        }
        None => {
            let mut st = s.borrow_mut();
            let deltas = std::mem::take(&mut st.deltas);
            if let Some(tx) = st.done.take() {
                let _ = tx.send(deltas);
            }
        }
    }
}

async fn drag(
    handle: AnyWindowHandle,
    board: &Entity<BoardView>,
    report: &Report,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    // Frame deltas: one move a frame, as the platform presents them.
    let (tx, rx) = futures::channel::oneshot::channel();
    let started = cx
        .update_window(handle, |_, window, cx| {
            let g = board.read(cx).geometry().clone();
            let (Some(at), Some((x, path))) = (lift_point(&g), drag_path(&g)) else {
                return Err("the board is not laid out for a drag".to_string());
            };
            if !press_and_lift(window, cx, at) || board.read(cx).store().drag().is_none() {
                cancel(window, cx);
                return Err("the card drag did not start".to_string());
            }
            let s = Rc::new(RefCell::new(Sweep {
                x,
                path: path.clone(),
                step: 0,
                last: None,
                deltas: Vec::with_capacity(FRAMES),
                done: Some(tx),
            }));
            window.on_next_frame(move |w, cx| sweep_frame(s, w, cx));
            Ok((at, x, path))
        })
        .map_err(|e| e.to_string())??;
    let deltas = rx.await.map_err(|e| e.to_string())?;
    let (at, x, path) = started;

    cx.update_window(handle, |_, window, cx| {
        cancel(window, cx);
        // Each move's event and draw, with every row re-rendering.
        let (mut events, mut draws, mut rows_rendered, mut lanes_rendered) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        if press_and_lift(window, cx, at) {
            for y in &path {
                let (rows, lane) = (row_renders(board, cx), lane_renders(board, cx));
                let t = Instant::now();
                move_to(window, cx, x, *y);
                events.push(t.elapsed());
                let t = Instant::now();
                window.draw(cx).clear(cx);
                draws.push(t.elapsed());
                rows_rendered.push(rendered_since(&rows, &row_renders(board, cx)).len());
                lanes_rendered.push(usize::from(lane_renders(board, cx) > lane));
            }
        }
        // The same sweep retargeted with no pointer event: only the rows the board
        // notifies re-render.
        let (mut hover_draws, mut hover_rows) = (Vec::new(), Vec::new());
        if board.read(cx).store().drag().is_some() {
            for y in &path {
                let rows = row_renders(board, cx);
                let t = Instant::now();
                board.update(cx, |b, cx| b.hover_at(x, *y, cx));
                window.draw(cx).clear(cx);
                hover_draws.push(t.elapsed());
                hover_rows.push(rendered_since(&rows, &row_renders(board, cx)).len());
            }
        }
        cancel(window, cx);
        let (b, estimated) = crate::perf::refresh_interval(window, cx);
        let rows_total = board.read(cx).store().rows().len();
        set(
            report,
            "drag",
            json!({
                "moves": path.len(),
                "rows": rows_total,
                "refresh_interval_ms": ms_f64(b),
                "refresh_interval_estimated": estimated,
                "frame_deltas": stats_json(frame_stats(&deltas, b + b / 2)),
                "per_move": {
                    "event": stats_json(frame_stats(&events, b)),
                    "draw": stats_json(frame_stats(&draws, b)),
                    "rows_rendered_mean": mean(rows_rendered.iter().copied()),
                    "open_lane_rendered_moves": lanes_rendered.iter().sum::<usize>(),
                },
                "per_move_board_notifies_only": {
                    "retarget_and_draw": stats_json(frame_stats(&hover_draws, b)),
                    "rows_rendered_mean": mean(hover_rows.iter().copied()),
                },
            }),
        );
    })
    .map_err(|e| e.to_string())
}

/// Open and close a card's "Dispatch to…" menu, timing each with its frame.
fn dispatch_menu(
    handle: AnyWindowHandle,
    board: &Entity<BoardView>,
    report: &Report,
    cx: &mut AsyncApp,
) {
    let id = cx.read_entity(board, |b, _| {
        b.store()
            .open_lane()
            .and_then(|l| l.cards.first().map(|c| c.id))
    });
    let Some(id) = id else {
        set(report, "dispatch_menu", json!({ "error": "no Open card" }));
        return;
    };
    let _ = cx.update_window(handle, |_, window, cx| {
        board.update(cx, |b, cx| b.select(id, cx));
        window.draw(cx).clear(cx);
    });
    let (mut opens, mut closes, mut shown) = (Vec::new(), Vec::new(), 0usize);
    for _ in 0..MENU_SAMPLES {
        let t = Instant::now();
        let _ = cx.update_window(handle, |_, window, cx| {
            board.update(cx, |b, cx| b.toggle_menu(id, window, cx));
        });
        let _ = cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
        });
        opens.push(t.elapsed());
        if cx.read_entity(board, |b, _| b.store().menu() == Some(id)) {
            shown += 1;
        }
        let t = Instant::now();
        let _ = cx.update_window(handle, |_, window, cx| {
            board.update(cx, |b, cx| b.toggle_menu(id, window, cx));
        });
        let _ = cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
        });
        closes.push(t.elapsed());
    }
    let b = cx
        .update_window(handle, |_, window, cx| budget(window, cx))
        .unwrap_or(Duration::from_micros(16_667));
    set(
        report,
        "dispatch_menu",
        json!({
            "opened": shown,
            "open_and_draw": stats_json(frame_stats(&opens, b)),
            "close_and_draw": stats_json(frame_stats(&closes, b)),
        }),
    );
}

/// Open the tag filter, then type into its search field.
fn filter(handle: AnyWindowHandle, board: &Entity<BoardView>, report: &Report, cx: &mut AsyncApp) {
    let lane = cx.read_entity(board, |b, _| b.open_lane().clone());
    let draw = |cx: &mut AsyncApp| {
        let _ = cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
        });
    };
    let mut opens = Vec::new();
    for i in 0..=FILTER_OPENS {
        let t = Instant::now();
        lane.update(cx, |l, cx| l.open_filter(cx));
        draw(cx);
        opens.push(t.elapsed());
        // The popover takes the keyboard into its field on the frame after it shows.
        draw(cx);
        if i < FILTER_OPENS {
            let _ = cx.update_window(handle, |_, window, cx| {
                lane.update(cx, |l, cx| l.close_filter(window, cx));
                window.draw(cx).clear(cx);
            });
        }
    }
    let is_open = cx.read_entity(&lane, |l, _| l.filter_open());
    let (mut keys, mut queries) = (Vec::new(), Vec::new());
    for k in filter_keys(FILTER_CYCLES) {
        let Ok(stroke) = Keystroke::parse(k) else {
            continue;
        };
        let t = Instant::now();
        let _ = cx.update_window(handle, |_, window, cx| {
            window.dispatch_keystroke(stroke, cx);
        });
        draw(cx);
        keys.push(t.elapsed());
        queries.push(cx.read_entity(&lane, |l, _| l.query().len()));
    }
    let b = cx
        .update_window(handle, |_, window, cx| budget(window, cx))
        .unwrap_or(Duration::from_micros(16_667));
    // The search grew to the whole word and back to empty: the keys reached the field.
    let typed = queries.iter().max().copied().unwrap_or(0) == 5 && queries.last() == Some(&0);
    set(
        report,
        "tag_filter",
        json!({
            "open": is_open,
            "keys_reached_the_field": typed,
            // The first open makes the field; the rest reuse it.
            "open_and_draw": stats_json(frame_stats(&opens[1..], b)),
            "first_open_and_draw_ms": ms_f64(opens[0]),
            "key_and_draw": stats_json(frame_stats(&keys, b)),
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::tasks::Task;

    fn task(id: i64, status: TaskStatus, wt: Option<&str>, blocked: &[i64]) -> TaskWithDeps {
        let mut t = Task::new(id, "a task", status);
        t.assigned_to = wt.map(String::from);
        let mut t = TaskWithDeps::new(t);
        t.blocked_by = blocked.to_vec();
        t
    }

    #[test]
    fn only_open_assigned_unblocked_cards_move() {
        let tasks = [
            task(1, TaskStatus::Open, Some("alpha"), &[]),
            task(2, TaskStatus::Open, None, &[]),
            task(3, TaskStatus::Active, Some("bravo"), &[]),
            task(4, TaskStatus::Open, Some("bravo"), &[1]),
            task(5, TaskStatus::Open, Some("main"), &[]),
        ];
        assert_eq!(
            movable(&tasks),
            [(1, "alpha".to_string()), (5, "main".to_string())]
        );
    }

    #[test]
    fn updates_release_then_dispatch_back_each_card_in_turn() {
        let moves = [(1, "alpha".to_string()), (5, "main".to_string())];
        assert_eq!(update_step(&moves, 0), Some((true, 1, "alpha")));
        assert_eq!(update_step(&moves, 1), Some((false, 1, "alpha")));
        assert_eq!(update_step(&moves, 2), Some((true, 5, "main")));
        assert_eq!(update_step(&moves, 4), Some((true, 1, "alpha")));
        assert_eq!(update_step(&[], 0), None);
    }

    fn rows(spans: &[(&str, f32)]) -> Vec<(String, VSpan)> {
        spans
            .iter()
            .map(|(k, top)| (k.to_string(), VSpan::new(*top, top + 128.0)))
            .collect()
    }

    #[test]
    fn a_row_moved_when_its_span_or_the_rows_area_moved() {
        let view = Some(Rect::new(300.0, 50.0, 1200.0, 700.0));
        let before = rows(&[("main", 0.0), ("alpha", 128.0), ("bravo", 256.0)]);
        assert!(moved_rows(&before, view, &before, view).is_empty());
        // A row went: the ones below moved up.
        let after = rows(&[("main", 0.0), ("bravo", 128.0)]);
        let moved = moved_rows(&before, view, &after, view);
        assert_eq!(moved, BTreeSet::from(["bravo".to_string()]));
        // The Open lane grew: every row moved sideways.
        let wider = Some(Rect::new(320.0, 50.0, 1200.0, 700.0));
        assert_eq!(moved_rows(&before, view, &before, wider).len(), 3);
    }

    #[test]
    fn the_accounting_splits_changed_moved_and_untouched_rows() {
        let set = |ks: &[&str]| ks.iter().map(|k| k.to_string()).collect::<BTreeSet<_>>();
        let r = account(
            &set(&["main", "alpha", "bravo"]),
            &set(&["main"]),
            &set(&["main", "alpha"]),
            true,
        );
        assert_eq!(
            r,
            UpdateRecord {
                rendered: 3,
                changed: 1,
                moved: 1,
                untouched_rendered: 1,
                open_lane_rendered: true,
            }
        );
        let v = records_json(&[r, UpdateRecord::default()]);
        assert_eq!(v["untouched_rows_rendered_total"], 1);
        assert_eq!(v["rows_rendered_mean"], 1.5);
        assert_eq!(v["updates_with_open_lane_rendered"], 1);
    }

    #[test]
    fn the_filter_types_a_tag_and_erases_it() {
        let keys = filter_keys(2);
        assert_eq!(keys.len(), 20);
        assert_eq!(&keys[..6], ["b", "u", "i", "l", "d", "backspace"]);
        assert!(keys[5..10].iter().all(|k| *k == "backspace"));
    }

    #[test]
    fn the_drag_sweeps_the_rows_area_clear_of_its_edges() {
        let g = DropGeometry {
            open: Some(Rect::new(10.0, 60.0, 250.0, 790.0)),
            rows_view: Some(Rect::new(260.0, 60.0, 1270.0, 790.0)),
            ..DropGeometry::default()
        };
        assert_eq!(lift_point(&g), Some((50.0, 138.0)));
        let (x, path) = drag_path(&g).unwrap();
        assert_eq!(x, 560.0);
        assert_eq!(path.len(), FRAMES);
        let pad = AUTOSCROLL_ZONE + 8.0;
        assert!(path.iter().all(|y| (60.0 + pad..=790.0 - pad).contains(y)));
        let short = DropGeometry {
            rows_view: Some(Rect::new(260.0, 60.0, 1270.0, 150.0)),
            ..DropGeometry::default()
        };
        assert!(drag_path(&short).is_none());
    }
}
