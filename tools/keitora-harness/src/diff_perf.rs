//! `perf diff`: what the diff view costs, measured in the shown window on the mock's
//! large change set (`large`: `proj-01/main`, 400 files, an 8 000-line highlighted file and
//! a 20 000-line plain one). The mock builds and caches its change set before any timing,
//! so its cost isn't counted.
//!
//! "Draw" is the CPU time of `window.draw` (render, layout, prepaint and paint), never
//! frame deltas.
//!
//! - **Open:** the view opened `OPEN_CYCLES` times (closed in between): open → the tree
//!   drawn, and open → the first file's rows drawn.
//! - **Select:** `SELECTS` files in a fixed order, each answered, then drawn.
//! - **Scroll:** the highlighted long file scrolled a page at a time over rows not seen
//!   before, `SCROLL_STEPS` steps, inline and side by side.
//! - **Toggle:** inline ↔ side by side, `TOGGLES` times.
//! - **Whole window:** `REDRAW_SAMPLES` refreshes.
//! - Reported only: a jump to the end of the 20 000-line file, and a re-measure of every
//!   row (what a width change costs).
//!
//! The report goes to stdout, and as JSON to `--perf-out`; then the app quits.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::executor::block_on;
use gpui_kit::{px, AnyWindowHandle, App, AppContext, AsyncApp, Entity, ListOffset, Window};
use keitora_demo::mock_diff::{LONG_FILE, SCHEMA_FILE};
use keitora_demo::Demo;
use keitora_surfaces::diff::FileDiffQuery;
use serde_json::{json, Value};

use crate::live_perf::{memory_json, ms_f64, stats_json};
use crate::perf::frame_stats;
use keitora_app::boot::{Scenario, ScenarioCtx};
use keitora_app::harness::diff::DiffView;
use keitora_app::harness::focus::FocusShell;
use keitora_app::harness::proc_stats;
use keitora_app::harness::rail::RailView;

/// The project and worktree the run opens (the large scenario's big change set).
pub const KEY: &str = "proj-01";
pub const WORKTREE: &str = "main";
/// Opens timed.
pub const OPEN_CYCLES: usize = 8;
/// Files selected.
pub const SELECTS: usize = 12;
/// Page scrolls per mode.
pub const SCROLL_STEPS: usize = 40;
/// Mode switches timed.
pub const TOGGLES: usize = 10;
/// Whole-window refreshes timed.
pub const REDRAW_SAMPLES: usize = 60;
/// Settling time after the first open.
pub const SETTLE: Duration = Duration::from_millis(1000);
/// The most polls an answer gets before the run gives up on it.
const MAX_POLLS: usize = 2_000;

/// How a diff perf run goes.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffPerfRun {
    pub scenario: String,
    pub reduced_motion: bool,
    pub out: Option<PathBuf>,
}

impl Scenario for DiffPerfRun {
    fn unthrottled(&self) -> bool {
        true
    }

    fn init(&self, cx: &mut App) {
        crate::platform_frames::record(cx);
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        let Some(shell) = ctx.shell else { return };
        let run = DiffPerfRun {
            reduced_motion: ctx.reduced_motion,
            ..self.clone()
        };
        let (handle, mock) = (ctx.window, ctx.demo);
        RailView::when_loaded(&ctx.rail, cx, move |cx| start(handle, shell, mock, run, cx));
    }
}

type Report = Rc<RefCell<serde_json::Map<String, Value>>>;

fn set(r: &Report, k: &str, v: Value) {
    r.borrow_mut().insert(k.to_string(), v);
}

fn budget(window: &Window, cx: &App) -> Duration {
    crate::perf::refresh_interval(window, cx).0
}

/// Start the run once the rail has loaded.
pub fn start(
    handle: AnyWindowHandle,
    shell: Entity<FocusShell>,
    mock: Demo,
    run: DiffPerfRun,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let report: Report = Rc::new(RefCell::new(serde_json::Map::new()));
        if let Err(e) = measure(handle, &shell, &mock, &report, cx).await {
            set(&report, "error", json!(e));
        }
        cx.update(|cx| finish(&run, &report, cx));
    })
    .detach();
}

/// Build and cache everything the mock serves for the change set, before any timing.
fn warm(mock: &Demo) -> Result<(usize, usize), String> {
    let rows = block_on(mock.keitora().diff.diff_summary(KEY, WORKTREE, true))
        .map_err(|e| e.to_string())?;
    block_on(mock.keitora().diff.diff_committed(KEY, WORKTREE, true)).map_err(|e| e.to_string())?;
    block_on(mock.keitora().diff.diff_base(KEY, WORKTREE)).map_err(|e| e.to_string())?;
    let long = rows
        .iter()
        .find(|r| r.path == LONG_FILE)
        .ok_or("the large change set has no long file")?;
    let d = block_on(mock.keitora().diff.file_diff(
        KEY,
        WORKTREE,
        &FileDiffQuery::for_row(long, true),
    ))
    .map_err(|e| e.to_string())?;
    let long_rows = d.hunks.iter().map(|h| h.lines.len()).sum();
    Ok((rows.len(), long_rows))
}

/// Run the executor a beat, then draw; repeat until `done` holds. Returns the polls taken.
async fn until(
    handle: AnyWindowHandle,
    view: &Entity<DiffView>,
    cx: &mut AsyncApp,
    done: impl Fn(&DiffView) -> bool,
) -> Result<usize, String> {
    for i in 0..MAX_POLLS {
        let ok = cx
            .update_window(handle, |_, _, cx| done(view.read(cx)))
            .map_err(|e| e.to_string())?;
        if ok {
            return Ok(i);
        }
        cx.background_executor()
            .timer(Duration::from_micros(200))
            .await;
    }
    Err("the diff view never answered".into())
}

fn draw(handle: AnyWindowHandle, cx: &mut AsyncApp) -> Result<Duration, String> {
    cx.update_window(handle, |_, window, cx| {
        let t = Instant::now();
        window.draw(cx).clear(cx);
        t.elapsed()
    })
    .map_err(|e| e.to_string())
}

fn open_view(
    handle: AnyWindowHandle,
    shell: &Entity<FocusShell>,
    cx: &mut AsyncApp,
) -> Result<Entity<DiffView>, String> {
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |s, cx| s.open_diff(KEY, WORKTREE, window, cx));
        shell.read(cx).diff().cloned()
    })
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "the diff view did not open".to_string())
}

async fn measure(
    handle: AnyWindowHandle,
    shell: &Entity<FocusShell>,
    mock: &Demo,
    report: &Report,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let (files, long_rows) = warm(mock)?;
    set(report, "files", json!(files));
    set(report, "long_rows", json!(long_rows));
    let frame = cx
        .update_window(handle, |_, window, cx| budget(window, cx))
        .map_err(|e| e.to_string())?;

    // Open, OPEN_CYCLES times.
    let (mut to_tree, mut to_file) = (Vec::new(), Vec::new());
    let mut view = None;
    for i in 0..OPEN_CYCLES {
        if i > 0 {
            cx.update_window(handle, |_, window, cx| {
                shell.update(cx, |s, cx| s.close_diff(window, cx));
                window.draw(cx).clear(cx);
            })
            .map_err(|e| e.to_string())?;
        }
        let t = Instant::now();
        let v = open_view(handle, shell, cx)?;
        draw(handle, cx)?;
        until(handle, &v, cx, |d| !d.tree_lines().is_empty()).await?;
        draw(handle, cx)?;
        to_tree.push(t.elapsed());
        until(handle, &v, cx, |d| d.settled()).await?;
        draw(handle, cx)?;
        to_file.push(t.elapsed());
        view = Some(v);
    }
    let view = view.ok_or("no open")?;
    set(
        report,
        "open",
        json!({
            "to_tree": stats_json(frame_stats(&to_tree, frame)),
            "to_file_painted": stats_json(frame_stats(&to_file, frame)),
        }),
    );
    cx.background_executor().timer(SETTLE).await;
    set(
        report,
        "memory_after_settle",
        memory_json(proc_stats::memory()),
    );

    // Select SELECTS files in a fixed order (sorted paths, skipping binaries and the long
    // files, which are timed on their own).
    let picks: Vec<String> = cx
        .update_window(handle, |_, _, cx| {
            let mut p: Vec<String> = view
                .read(cx)
                .files()
                .iter()
                .filter(|f| !f.binary && f.path != LONG_FILE && f.path != SCHEMA_FILE)
                .map(|f| f.path.clone())
                .collect();
            p.sort();
            p.into_iter().take(SELECTS).collect()
        })
        .map_err(|e| e.to_string())?;
    let mut selects = Vec::new();
    for path in &picks {
        select(handle, &view, path, cx).await?;
        selects.push(draw(handle, cx)?);
    }
    set(
        report,
        "select",
        json!({ "draw": stats_json(frame_stats(&selects, frame)) }),
    );

    // Scroll the highlighted long file, inline then side by side.
    let mut scroll = serde_json::Map::new();
    for (name, sbs) in [("inline", false), ("sbs", true)] {
        set_mode(handle, &view, sbs, cx)?;
        select(handle, &view, SCHEMA_FILE, cx).await?;
        top(handle, &view, cx)?;
        draw(handle, cx)?;
        let page = cx
            .update_window(handle, |_, window, _| {
                window.viewport_size().height - px(120.)
            })
            .map_err(|e| e.to_string())?;
        let mut steps = Vec::new();
        for _ in 0..SCROLL_STEPS {
            cx.update_window(handle, |_, _, cx| {
                view.read(cx).list_state().scroll_by(page)
            })
            .map_err(|e| e.to_string())?;
            steps.push(draw(handle, cx)?);
        }
        scroll.insert(
            name.into(),
            json!({ "draw": stats_json(frame_stats(&steps, frame)) }),
        );
    }
    set(report, "scroll", Value::Object(scroll));

    // Toggle the mode.
    top(handle, &view, cx)?;
    let mut toggles = Vec::new();
    for i in 0..TOGGLES {
        set_mode(handle, &view, i % 2 == 0, cx)?;
        toggles.push(draw(handle, cx)?);
    }
    set(
        report,
        "toggle",
        json!({ "draw": stats_json(frame_stats(&toggles, frame)) }),
    );

    // The whole window.
    let mut full = Vec::new();
    for _ in 0..REDRAW_SAMPLES {
        cx.update_window(handle, |_, window, _| window.refresh())
            .map_err(|e| e.to_string())?;
        full.push(draw(handle, cx)?);
    }
    set(
        report,
        "redraw",
        json!({ "whole_window": stats_json(frame_stats(&full, frame)) }),
    );

    // Reported only: a re-measure of every row, and a jump to the long file's end.
    let remeasure = {
        cx.update_window(handle, |_, _, cx| view.read(cx).list_state().remeasure())
            .map_err(|e| e.to_string())?;
        draw(handle, cx)?
    };
    select(handle, &view, LONG_FILE, cx).await?;
    draw(handle, cx)?;
    let jump = {
        cx.update_window(handle, |_, _, cx| {
            let list = view.read(cx).list_state();
            list.scroll_to(ListOffset {
                item_ix: list.item_count().saturating_sub(1),
                offset_in_item: px(0.),
            });
        })
        .map_err(|e| e.to_string())?;
        draw(handle, cx)?
    };
    set(report, "remeasure", json!({ "draw_ms": ms_f64(remeasure) }));
    set(report, "jump_end", json!({ "draw_ms": ms_f64(jump) }));
    Ok(())
}

async fn select(
    handle: AnyWindowHandle,
    view: &Entity<DiffView>,
    path: &str,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |v, cx| v.select(path, cx))
    })
    .map_err(|e| e.to_string())?;
    until(handle, view, cx, |d| {
        d.file_path() == Some(path) && d.settled()
    })
    .await?;
    Ok(())
}

fn set_mode(
    handle: AnyWindowHandle,
    view: &Entity<DiffView>,
    sbs: bool,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |v, cx| v.set_sbs(sbs, cx))
    })
    .map_err(|e| e.to_string())
}

fn top(handle: AnyWindowHandle, view: &Entity<DiffView>, cx: &mut AsyncApp) -> Result<(), String> {
    cx.update_window(handle, |_, _, cx| {
        view.read(cx).list_state().scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        })
    })
    .map_err(|e| e.to_string())
}

fn finish(run: &DiffPerfRun, report: &Report, cx: &mut App) {
    let mut body = report.borrow().clone();
    body.insert("scenario".into(), json!(run.scenario));
    body.insert("reduced_motion".into(), json!(run.reduced_motion));
    let report = Value::Object(body);
    let text = serde_json::to_string_pretty(&report).unwrap_or_default();
    println!("keitora-harness: diff perf\n{text}");
    if let Some(path) = &run.out {
        crate::perf::emit_report(path, &report);
    }
    cx.quit();
}
