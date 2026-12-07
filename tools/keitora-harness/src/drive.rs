//! Scripted runs of the focus view, for a `--features perf` build:
//!
//! - **`perf typing`**: the spike's typing workload in the shown pane, with the
//!   rail live next to it. Each key goes in through the pane's text path, released
//!   by the high-resolution injector thread (or GPUI timers), and is timed hop by hop
//!   to its paint. The results file has the spike's shape and is scrubbed.
//! - **`smoke`**: two lanes are opened, typed into, pasted into and scrolled, then
//!   the app closes its panes. The first lane also drag-selects, searches its history,
//!   checks which modes and OSC 8 links survive the byte stream, and hovers a link
//!   ([`select_search`]).
//!
//! On `--terminals isolated-patched` (the only real terminals: the pane needs
//! keitora-herdr's byte stream) both run on the private server: the smoke then
//! also checks its teardown (no private pane left, the Job empty, the live identity
//! and shared state unchanged) and that the live server's `pane list` is the same
//! before and after; the typing run can keep `--load-panes` extra private panes
//! printing while it types, as the live server's other panes would.
//!
//! On the mock, `--load-panes` keeps hidden panes redrawing like TUIs instead
//! ([`crate::mock_load`]), and `--screen dense|dense-stream` fills the typed pane under its
//! prompt (and keeps repainting its bottom rows), optionally with the pointer parked over
//! it (`--pointer-over-pane`), so the hover's link rescan runs on every frame.
//!
//! With `--pane-agent fake-redraw` (the private server only) the typing run launches the
//! fake agent in its redraw mode from the shown pane's shell before each repeat, from a
//! throwaway Test home deleted at the end, and types into its frame instead of the shell
//! ([`fake_agent`]). `--load-label` only names, in the report's `env.load_profile`, the load
//! a runner keeps beside the run.
//!
//! Both only ever drive panes this process created. `pane list` (read-only) is the
//! only call that sees anyone else's.
//!
//! Every wait is woken by what it waits for ([`Wake`]: the shell's notifies and any
//! pane's changes, shown or hidden) and bounded by a timeout on the executor's clock;
//! the only fixed sleeps are where idling is the point (the pause after Ctrl+C, and
//! the GPUI injector's key spacing).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::{AnyWindowHandle, App, AppContext, AsyncApp, Entity};
use keitora_harness::isolated::{live_target, pane_diff, PaneDiff};
use keitora_live::server::herdr::PaneInfo;
use keitora_live::server::scratch::{canonical_root, scratch_root};
use keitora_probe::inject::{self, Injected};
use keitora_probe::round_ms;
use keitora_probe::scrub::{identity, write_public_json, Scrubber};
use keitora_probe::typing::{
    latency_result, pooled, typing_keys, Results, RunResult, TypingRun, DROP_TIMEOUT,
};
use keitora_probe::PERF_DIR;
use keitora_term::wheel::ScrollDirection;
use keitora_terminal::source::{gate_cmd, gate_marker};
use serde_json::{json, Value};

use crate::cli::{value_name, InjectorChoice, PaneAgent, ScreenChoice, TerminalsChoice};
use crate::mock_load::{dense_fill, Kind, MockLoad, PROMPT_ROWS};
use crate::perf::{reset_counters, Since};
use crate::stats::ms;
use keitora_app::boot::{Scenario, ScenarioCtx};
use keitora_app::harness::focus::pane::{PaneObserver, TerminalPane};
use keitora_app::harness::focus::probe::{
    at_prompt, has_row, open_load_panes, ready_pane, shows, typing_start, wait_for, TypingProbe,
    Wake, START_TIMEOUT,
};
use keitora_app::harness::focus::FocusShell;
use keitora_core::run::RunSettings;

mod fake_agent;
mod select_search;

/// The spike's seed, so the keys typed are the same ones.
pub const SEED: u64 = 0x006b_6569_746f_7261;
/// A key every 50 ms with the GPUI injector.
const KEY_INTERVAL: Duration = Duration::from_millis(50);
/// Every echoed key must be painted within this, or the repeat is flagged.
const PAINT_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a `cls` may take to bring the prompt back to the top row.
const GATE_TIMEOUT: Duration = Duration::from_secs(10);
/// The pause after Ctrl+C, before the screen is cleared.
const SETTLE: Duration = Duration::from_millis(300);
/// The ready gates between repeats use markers from here up (the source's own
/// creation gates count from 1).
const GATE_BASE: u32 = 9_000;
/// The load loops' end markers count from here up.
const LOAD_BASE: u32 = 20_000;
/// The first line every load loop prints.
const LOAD_FIRST_LINE: &str = "load 1.1";
/// How long a load loop may take to print its first line.
const LOAD_START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one load round lasts, roughly (15 lines, then a 1 s ping).
const LOAD_ROUND: Duration = Duration::from_millis(1050);
/// How long past its computed end a load loop may run.
const LOAD_GRACE: Duration = Duration::from_secs(15);

/// Set when a drive fails; the process exits non-zero.
static FAILED: AtomicBool = AtomicBool::new(false);

pub fn failed() -> bool {
    FAILED.load(Ordering::SeqCst)
}

/// How a drive runs.
#[derive(Clone, Debug)]
pub struct DriveOptions {
    pub keys: usize,
    pub runs: u32,
    pub injector: InjectorChoice,
    pub out: Option<PathBuf>,
    /// The mock (a dry run), or Scratch panes on a private keitora-herdr server.
    pub terminals: TerminalsChoice,
    /// Extra panes printing while the typing run types.
    pub load_panes: usize,
    /// What the typed pane shows while keys are typed (the mock only).
    pub screen: ScreenChoice,
    /// Park the pointer over the dense screen before the first key.
    pub pointer_over_pane: bool,
    /// The Demo world's scenario, for the report's `env`.
    pub scenario: String,
    /// What runs in the typed pane: its shell, or the fake agent's redraw mode.
    pub pane_agent: PaneAgent,
    /// The load a runner keeps beside the run, for the report's `env.load_profile`.
    pub load_label: Option<String>,
}

impl DriveOptions {
    /// Real herdr panes, on the private server.
    fn herdr(&self) -> bool {
        self.terminals.is_herdr()
    }

    fn terminals_name(&self) -> &'static str {
        match self.terminals {
            TerminalsChoice::Mock => "mock",
            TerminalsChoice::IsolatedPatched => "isolated-patched (private patched server)",
            // Refused for drive runs at parse time.
            TerminalsChoice::Managed => "managed (refused for drive runs)",
        }
    }
}

/// A scripted run of the focus view as a [`Scenario`]: `perf typing` (`typing`) or the
/// smoke, on the terminals `opts` names (`pin`: the patched build for a private server).
#[derive(Clone, Debug)]
pub struct DriveRun {
    pub typing: bool,
    pub opts: DriveOptions,
    pub pin: Option<PathBuf>,
}

impl Scenario for DriveRun {
    fn unthrottled(&self) -> bool {
        true
    }

    fn init(&self, cx: &mut App) {
        crate::platform_frames::record(cx);
    }

    fn terminals(&self, _: &RunSettings) -> Option<keitora_app::boot::Terminals> {
        (self.opts.terminals == TerminalsChoice::IsolatedPatched)
            .then(|| crate::patched::patched_terminals(self.pin.clone(), self.opts.out.clone()))
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        let Some(shell) = ctx.shell else { return };
        if self.typing {
            start_typing(ctx.window, shell, self.opts.clone(), cx);
        } else {
            start_smoke(ctx.window, shell, self.opts.clone(), cx);
        }
    }

    fn exit_code(&self) -> i32 {
        i32::from(failed())
    }
}

/// A bounded cmd loop for a load pane: `rounds` rounds of 15 `echo`ed lines and a
/// one-second `ping` to the loopback, then the end marker
/// ([`load_done_marker`]`(n)`, escaped so the echoed command line never shows it).
/// It ends on its own: Ctrl+C does not reliably break an interactive `for /l`
/// whose body runs a child process. It names no path and touches no file.
pub fn load_cmd(rounds: u32, n: u32) -> String {
    format!(
        "(for /l %i in (1,1,{rounds}) do @((for /l %j in (1,1,15) do @echo load %i.%j) & ping -n 2 127.0.0.1 >nul)) & echo LOAD_DONE_^{n}\r"
    )
}

pub fn load_done_marker(n: u32) -> String {
    format!("LOAD_DONE_{n}")
}

/// Rounds that cover a typing run of `keys` keys (about 58 ms each, the injector's
/// 50 ms base plus its mean offset) and two seconds of lead-in.
pub fn load_rounds(keys: usize) -> u32 {
    let typing_ms = keys as u64 * 58;
    u32::try_from(typing_ms / 1000 + 2).unwrap_or(u32::MAX)
}

async fn sleep(cx: &AsyncApp, d: Duration) {
    cx.background_executor().timer(d).await;
}

/// Why the typing run has no pane to type into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoPane {
    /// The stage is in its error state.
    StageError(String),
    /// Opening the load panes failed (and said why already).
    LoadFailed,
    /// The shown pane never reached a bare prompt in time.
    NoPrompt,
}

/// The note a missing pane adds to the run, if it has one of its own.
pub fn no_pane_note(why: &NoPane) -> Option<String> {
    match why {
        NoPane::StageError(e) => Some(format!("the stage is in its error state: {e}")),
        NoPane::LoadFailed => None,
        NoPane::NoPrompt => Some("the shown pane never reached a bare prompt".into()),
    }
}

/// Whether the private server's guards recorded a stock live server at its start: the
/// `stock_absent` its start report carries (`start`, [`FocusShell::server_start`]). The one
/// decision the run's stock pane accounting follows, so it can never disagree with the
/// guards; a start that records none fails closed.
pub fn stock_recorded(start: Option<&Value>) -> Result<bool, String> {
    match start
        .and_then(|v| v.get("stock_absent"))
        .and_then(Value::as_bool)
    {
        Some(absent) => Ok(!absent),
        None => Err("the private server's start records no stock server decision".into()),
    }
}

/// The stock live server's `pane list`, read-only, when the guards recorded one (`stock`,
/// [`stock_recorded`]); `None` otherwise (then nothing is called on it).
async fn pane_list(cx: &AsyncApp, stock: bool) -> Result<Option<Vec<PaneInfo>>, String> {
    if !stock {
        return Ok(None);
    }
    cx.background_executor()
        .spawn(async move {
            let vars: Vec<_> = std::env::vars_os().collect();
            live_target(&vars)
                .map_err(|e| e.to_string())?
                .client()
                .pane_list()
                .map(Some)
                .map_err(|e| e.to_string())
        })
        .await
}

/// The stock live server's panes before and after a run, as the report's
/// `live_accounting`, and whether they show it untouched. `None` on either side: no stock
/// server ran then. A stock server that appears or goes during the run is not clean.
pub fn live_accounting(before: Option<&[PaneInfo]>, after: Option<&[PaneInfo]>) -> (Value, bool) {
    let d = match (before, after) {
        (Some(before), Some(after)) => Some(pane_diff(before, after)),
        (None, None) => None,
        (before, after) => {
            return (
                json!({
                    "live_panes_before": before.map(<[PaneInfo]>::len),
                    "live_panes_after": after.map(<[PaneInfo]>::len),
                    "stock_absent": false,
                    "stock_changed": if before.is_none() {
                        "a stock server appeared during the run"
                    } else {
                        "the stock server went during the run"
                    },
                }),
                false,
            )
        }
    };
    // With no stock server, nothing ran to be touched: the smoke's pass rule still reads it.
    let untouched = d.as_ref().is_none_or(PaneDiff::untouched);
    let json = json!({
        "live_panes_before": before.map(<[PaneInfo]>::len),
        "live_panes_after": after.map(<[PaneInfo]>::len),
        "missing": d.as_ref().map(|d| d.missing.len()),
        "changed": d.as_ref().map(|d| d.changed.len()),
        "new": d.as_ref().map(|d| d.new.len()),
        "identical": d.as_ref().map(PaneDiff::identical),
        "untouched": untouched,
        "stock_absent": d.is_none(),
    });
    (json, untouched)
}

/// The root the run's panes live under: every isolated run's private home sits in the
/// perf root, the mock's Scratch panes in the Scratch root.
fn run_root(terminals: TerminalsChoice) -> PathBuf {
    match terminals {
        TerminalsChoice::IsolatedPatched => std::env::temp_dir().join(PERF_DIR),
        // Refused for drive runs at parse time; the mock's root keeps the match whole.
        TerminalsChoice::Mock | TerminalsChoice::Managed => scratch_root(),
    }
}

/// Scrubs the run root, the username and the machine name.
fn report_scrubber(terminals: TerminalsChoice) -> Scrubber {
    let (user, host) = identity();
    Scrubber::new(&run_root(terminals), &user, &host)
}

/// Write a report: scrubbed of the run root, the username and the machine name.
/// Its `env` gets the GPUI platform's patches and vsync mode, and it gets the counters
/// (zeroed at `since`), the process metrics and the memory source.
fn write_report(opts: &DriveOptions, value: &Value, since: Since) {
    let value = &{
        let mut v = value.clone();
        crate::platform_frames::add_env(&mut v);
        crate::perf::add_probe_objects(&mut v, since, None);
        v
    };
    let path = opts.out.as_ref();
    let scrubber = report_scrubber(opts.terminals);
    match keitora_probe::scrub::scrubbed_pretty(value, &scrubber) {
        Ok(text) => println!("{text}"),
        Err(e) => eprintln!("keitora-harness: could not render the report: {e}"),
    }
    if let Some(path) = path {
        if let Err(e) = write_public_json(path, value, &scrubber) {
            eprintln!("keitora-harness: could not write the report: {e}");
        }
    }
}

/// Start a load loop in every load pane, sized to cover `keys` keys, and wait for
/// each to print its first line. Returns when the loops should end.
async fn start_load(
    load: &[Entity<TerminalPane>],
    keys: usize,
    repeat: u32,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Result<Instant, String> {
    let rounds = load_rounds(keys);
    for (i, p) in load.iter().enumerate() {
        let n = LOAD_BASE + repeat * 10 + i as u32;
        p.update(cx, |p, cx| p.send_text(&load_cmd(rounds, n), cx));
    }
    let ends = Instant::now() + LOAD_ROUND * rounds;
    let started = wait_for(cx, wake, LOAD_START_TIMEOUT, |cx| {
        load.iter().all(|p| has_row(p, cx, LOAD_FIRST_LINE))
    })
    .await;
    if started {
        Ok(ends)
    } else {
        Err("a load loop never printed its first line".into())
    }
}

/// Wait for every load loop's end marker, up to [`LOAD_GRACE`] past `ends`.
async fn wait_load(
    load: &[Entity<TerminalPane>],
    ends: Instant,
    repeat: u32,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let timeout = ends.saturating_duration_since(Instant::now()) + LOAD_GRACE;
    let markers: Vec<String> = (0..load.len())
        .map(|i| load_done_marker(LOAD_BASE + repeat * 10 + i as u32))
        .collect();
    let done = wait_for(cx, wake, timeout, |cx| {
        load.iter().zip(&markers).all(|(p, m)| has_row(p, cx, m))
    })
    .await;
    if done {
        Ok(())
    } else {
        Err("a load loop was still running after its grace".into())
    }
}

/// Close the panes (the source with them) and quit.
fn finish(shell: &Entity<FocusShell>, cx: &mut AsyncApp) {
    shell.update(cx, |s, cx| s.shutdown(cx));
    cx.update(|cx| cx.quit());
}

// ── The mock's load, dense screens and pointer ───────────────────────────────

/// How long the dense fill may take to reach the typed pane's model.
const FILL_TIMEOUT: Duration = Duration::from_secs(5);

/// A registry counter's value now (0 in a build without the registry).
fn counter(name: &str) -> u64 {
    keitora_app::harness::counters::snapshot()
        .counter(name)
        .unwrap_or(0)
}

/// Where `--pointer-over-pane` parks the pointer, as a `(col, row)` cell of a
/// `cols` x `rows` pane: the centre of the dense fill, or nowhere without the flag (then
/// no pointer is over the pane and the hover's link rescan never runs).
pub fn pointer_target(pointer_over_pane: bool, cols: u16, rows: u16) -> Option<(usize, usize)> {
    pointer_over_pane.then(|| {
        let top = usize::from(PROMPT_ROWS.min(rows));
        (usize::from(cols) / 2, (top + usize::from(rows)) / 2)
    })
}

/// What a typing run measured beside the keys, summed over its repeats, for the pooled
/// row's `values`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ExtraValues {
    /// Load panes opened, and the mock frames they were pushed.
    pub load_panes: usize,
    pub load_frames: u64,
    /// The typed pane's grid.
    pub grid: Option<(u16, u16)>,
    /// Keys typed, and the grid rows rebuilt meanwhile.
    pub keys: u64,
    pub rows_rebuilt: u64,
    /// Whether the pointer was parked over the pane, the link rows rescanned meanwhile and
    /// the seconds they were counted over.
    pub pointer_over_pane: bool,
    pub link_row_scans: u64,
    pub seconds: f64,
}

impl ExtraValues {
    /// The pooled row's values: `load_panes`, `load_frames`, `grid_cols`, `grid_rows`,
    /// `rows_rebuilt_per_key`, `link_row_scans_per_s` and `pointer_over_pane`.
    pub fn values(&self) -> BTreeMap<String, f64> {
        let mut v = BTreeMap::new();
        v.insert("load_panes".into(), self.load_panes as f64);
        v.insert("load_frames".into(), self.load_frames as f64);
        if let Some((cols, rows)) = self.grid {
            v.insert("grid_cols".into(), f64::from(cols));
            v.insert("grid_rows".into(), f64::from(rows));
        }
        if self.keys > 0 {
            let per_key = self.rows_rebuilt as f64 / self.keys as f64;
            v.insert("rows_rebuilt_per_key".into(), round_ms(per_key, 2));
        }
        let per_s = if self.seconds > 0.0 {
            self.link_row_scans as f64 / self.seconds
        } else {
            0.0
        };
        v.insert("link_row_scans_per_s".into(), round_ms(per_s, 2));
        v.insert(
            "pointer_over_pane".into(),
            if self.pointer_over_pane { 1.0 } else { 0.0 },
        );
        v
    }
}

/// Fill the typed pane under its prompt rows and wait for the fill to reach its model.
async fn fill_dense(
    mock: &keitora_terminal::source::mock::MockSource,
    pane: &Entity<TerminalPane>,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> bool {
    let (lane, (cols, rows)) = pane.read_with(cx, |p, _| (p.lane().to_string(), p.model().size()));
    mock.push_bytes(&lane, &dense_fill(cols, rows));
    let last = usize::from(rows.saturating_sub(1));
    wait_for(cx, wake, FILL_TIMEOUT, |cx| {
        pane.read_with(cx, |p, _| p.model().row_text(last).starts_with('r')) && at_prompt(pane, cx)
    })
    .await
}

/// Park the pointer over the pane's cell `(col, row)`: one window mouse move, as a real
/// pointer resting there sends.
fn park_pointer(
    handle: AnyWindowHandle,
    pane: &Entity<TerminalPane>,
    (col, row): (usize, usize),
    cx: &mut AsyncApp,
) -> bool {
    let Some(at) = pane.read_with(cx, |p, _| p.cell_center(col, row)) else {
        return false;
    };
    cx.update_window(handle, |_, window, cx| {
        window.dispatch_event(crate::scripted::input_move(at, false), cx);
        window.refresh();
    })
    .is_ok()
}

/// The lanes and sizes of `panes`, for the mock's pushing tasks.
pub(crate) fn lane_sizes(
    panes: &[Entity<TerminalPane>],
    cx: &mut AsyncApp,
) -> Vec<(String, (u16, u16))> {
    panes
        .iter()
        .map(|p| p.read_with(cx, |p, _| (p.lane().to_string(), p.model().size())))
        .collect()
}

// ── The typing run ───────────────────────────────────────────────────────────

/// Start `perf typing` on the shown pane.
pub fn start_typing(
    handle: AnyWindowHandle,
    shell: Entity<FocusShell>,
    opts: DriveOptions,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut runs = Vec::new();
        let mut repeats = Vec::new();
        let mut notes = Vec::new();
        let mut since = Since::ProcessStart;
        let keys = typing_keys(SEED, opts.keys);
        let mut grid = String::new();
        let mut extra = ExtraValues::default();
        let wake = Wake::new(&shell, cx);
        let stage_error = shell.read_with(cx, |s, _| s.stage_error().map(str::to_string));
        // The fake agent's Test home, kept until the panes are closed, then deleted.
        let mut fake_home = None;
        let load = match (&stage_error, opts.load_panes) {
            (None, n) if n > 0 => match open_load_panes(&shell, n, &wake, cx).await {
                Ok(panes) => Ok(panes),
                Err(e) => {
                    notes.push(e);
                    Err(NoPane::LoadFailed)
                }
            },
            _ => Ok(Vec::new()),
        };
        let pane = match (stage_error, load) {
            (Some(e), _) => Err(NoPane::StageError(e)),
            (None, Err(why)) => Err(why),
            (None, Ok(load)) => ready_pane(&shell, &wake, cx, START_TIMEOUT)
                .await
                .map(|pane| (pane, load))
                .ok_or(NoPane::NoPrompt),
        };
        match pane {
            Err(why) => {
                notes.extend(no_pane_note(&why));
                FAILED.store(true, Ordering::SeqCst);
            }
            Ok((pane, load)) => {
                let (cols, rows) = pane.read_with(cx, |p, _| p.model().size());
                grid = format!("{cols}x{rows}");
                extra.grid = Some((cols, rows));
                extra.load_panes = load.len();
                let mock = shell.read_with(cx, |s, _| s.mock().cloned());
                let mut parked = false;
                // No repeat runs without the fake agent it was asked to type into.
                let mut repeats_to_run = opts.runs;
                if opts.pane_agent == PaneAgent::FakeRedraw {
                    match fake_agent::FakeHome::create() {
                        Ok(home) => fake_home = Some(home),
                        Err(e) => {
                            notes.push(format!("the fake agent's Test home: {e}"));
                            FAILED.store(true, Ordering::SeqCst);
                            repeats_to_run = 0;
                        }
                    }
                }
                for r in 1..=repeats_to_run {
                    if let Err(screen) = gate(&pane, &wake, cx, GATE_BASE + r).await {
                        notes.push(format!(
                            "repeat {r}: the ready gate never passed; screen tail {screen}"
                        ));
                        repeats.push((true, BTreeMap::new()));
                        continue;
                    }
                    if let Some(home) = &fake_home {
                        if let Err(e) = fake_agent::launch(home, &pane, &wake, cx).await {
                            notes.push(format!("repeat {r}: {e}"));
                            repeats.push((true, BTreeMap::new()));
                            continue;
                        }
                    }
                    if opts.screen != ScreenChoice::Normal {
                        let filled = match &mock {
                            Some(m) => fill_dense(m, &pane, &wake, cx).await,
                            None => false,
                        };
                        if !filled {
                            notes.push(format!("repeat {r}: the dense fill never showed"));
                            repeats.push((true, BTreeMap::new()));
                            continue;
                        }
                    }
                    // The pointer is parked once, before the first key, and never moves.
                    if let (false, Some(cell)) =
                        (parked, pointer_target(opts.pointer_over_pane, cols, rows))
                    {
                        parked = park_pointer(handle, &pane, cell, cx);
                        extra.pointer_over_pane = parked;
                        if !parked {
                            notes.push("the pointer could not be parked over the pane".into());
                        }
                    }
                    // On the mock, the load panes redraw like TUIs; on the private server
                    // they run a bounded loop.
                    let mut mock_load = None;
                    let ends = match (&mock, load.is_empty()) {
                        (_, true) => None,
                        (Some(m), false) => {
                            mock_load =
                                Some(MockLoad::start(m, Kind::Tui, lane_sizes(&load, cx), cx));
                            None
                        }
                        (None, false) => match start_load(&load, keys.len(), r, &wake, cx).await {
                            Ok(ends) => Some(ends),
                            Err(e) => {
                                notes.push(format!("repeat {r}: {e}"));
                                None
                            }
                        },
                    };
                    let stream = match (&mock, opts.screen) {
                        (Some(m), ScreenChoice::DenseStream) => Some(MockLoad::start(
                            m,
                            Kind::Stream,
                            lane_sizes(std::slice::from_ref(&pane), cx),
                            cx,
                        )),
                        _ => None,
                    };
                    // The counters cover the typing: from just before the first key of the
                    // first repeat, the pane ready and the load panes up.
                    if since == Since::ProcessStart {
                        since = reset_counters();
                    }
                    let (rebuilt, scans, t0) = (
                        counter("rows_rebuilt"),
                        counter("link_row_scans"),
                        Instant::now(),
                    );
                    let (mut result, samples) =
                        typing_once(&pane, &wake, cx, &opts, r, &keys).await;
                    extra.seconds += t0.elapsed().as_secs_f64();
                    // Back to the shell for the next gate: the agent ends on a typed `exit`.
                    if fake_home.is_some() {
                        if let Err(e) = fake_agent::quit(&pane, &wake, cx).await {
                            result.notes.push(e);
                        }
                    }
                    extra.keys += keys.len() as u64;
                    extra.rows_rebuilt += counter("rows_rebuilt").saturating_sub(rebuilt);
                    extra.link_row_scans += counter("link_row_scans").saturating_sub(scans);
                    if let Some(s) = stream {
                        s.stop();
                    }
                    if let Some(l) = mock_load {
                        let frames = l.stop();
                        extra.load_frames += frames;
                        result.values.insert("load_frames".into(), frames as f64);
                    }
                    if let Some(ends) = ends {
                        if let Err(e) = wait_load(&load, ends, r, &wake, cx).await {
                            result.notes.push(e);
                        }
                    }
                    result.values.insert("load_panes".into(), load.len() as f64);
                    repeats.push((result.flagged.is_some(), samples));
                    runs.push(result);
                }
                pane.update(cx, |p, cx| p.send_bytes(&[3], cx));
            }
        }
        runs.push(pooled("typing", &repeats));
        if let Some(r) = runs.last_mut() {
            r.notes.append(&mut notes);
            r.values.extend(extra.values());
        }
        let mut env = typing_env(handle, &opts, &grid, &shell, cx).await;
        // Close the panes now, so a private server's teardown goes in the report.
        shell.update(cx, |s, cx| s.shutdown(cx));
        if let Some(report) = shell.read_with(cx, |s, _| s.server_report()) {
            env.insert("private_server_teardown".into(), report.summary.clone());
            if !report.clean {
                FAILED.store(true, Ordering::SeqCst);
            }
        }
        if let Some(home) = fake_home {
            if let Err(e) = home.remove(cx).await {
                eprintln!("keitora-harness: {e}");
            }
        }
        let processes = match opts.terminals {
            // The panes read the private server's byte stream directly: no
            // control-client processes.
            TerminalsChoice::IsolatedPatched => vec![
                "keitora-harness.exe".into(),
                "keitora-herdr.exe (private server, in its own Job)".into(),
            ],
            TerminalsChoice::Mock | TerminalsChoice::Managed => vec!["keitora-harness.exe".into()],
        };
        let results = Results {
            app: "keitora-harness".into(),
            host: identity().1,
            run_root: canonical_root(&run_root(opts.terminals))
                .to_string_lossy()
                .into_owned(),
            processes,
            env,
            runs,
        };
        eprintln!(
            "keitora-harness: typing done in {:.1} s",
            started.elapsed().as_secs_f64()
        );
        let mut report = serde_json::to_value(&results).unwrap_or_default();
        with_load_profile(&mut report, opts.load_label.as_deref());
        write_report(&opts, &report, since);
        finish(&shell, cx);
    })
    .detach();
}

/// Record the load a runner kept beside the run (`--load-label`) as the report's
/// `env.load_profile`: the label, or `null` without one.
fn with_load_profile(report: &mut Value, label: Option<&str>) {
    if let Some(env) = report.get_mut("env").and_then(Value::as_object_mut) {
        env.insert("load_profile".into(), json!(label));
    }
}

/// Between repeats, as the spike did: Ctrl+C (through the key path), a pause, then
/// `cls & echo RDY_^n` on a cleared screen, until the marker has printed and the
/// prompt is back. On failure, the screen's last rows and the cursor, for the notes.
async fn gate(
    pane: &Entity<TerminalPane>,
    wake: &Wake,
    cx: &mut AsyncApp,
    n: u32,
) -> Result<(), String> {
    pane.update(cx, |p, cx| p.send_bytes(&[3], cx));
    sleep(cx, SETTLE).await;
    let marker = gate_marker(n);
    pane.update(cx, |p, cx| {
        p.send_text(&format!("cls & {}", gate_cmd(n)), cx)
    });
    let passed = wait_for(cx, wake, GATE_TIMEOUT, |cx| {
        has_row(pane, cx, &marker) && at_prompt(pane, cx)
    })
    .await;
    if passed {
        return Ok(());
    }
    Err(pane.read_with(cx, |p, _| {
        let m = p.model();
        let rows: Vec<String> = (0..usize::from(m.size().1))
            .map(|r| m.row_text(r))
            .filter(|t| !t.trim().is_empty())
            .collect();
        let tail = &rows[rows.len().saturating_sub(4)..];
        format!("{tail:?}, cursor {:?}", m.cursor())
    }))
}

/// One repeat into `pane`: the spike's `typing_once`, on the focus view's pane.
async fn typing_once(
    pane: &Entity<TerminalPane>,
    wake: &Wake,
    cx: &mut AsyncApp,
    opts: &DriveOptions,
    repeat: u32,
    keys: &[char],
) -> (RunResult, BTreeMap<String, Vec<f64>>) {
    let Some(start) = pane.read_with(cx, |p, _| typing_start(p.model())) else {
        let r = latency_result(
            "typing",
            repeat,
            &BTreeMap::new(),
            Some("no bare prompt to type at".into()),
        );
        return (r, BTreeMap::new());
    };
    let probe = Rc::new(TypingProbe::default());
    probe.begin(TypingRun::new(keys, start, DROP_TIMEOUT));
    let hooked: Rc<dyn PaneObserver> = probe.clone();
    pane.update(cx, |p, _| p.observe(hooked.clone()));
    let timer_before = inject::timer_resolution();
    let t0 = Instant::now();
    let mut injector_error = None;
    let release = |cx: &mut AsyncApp, i: usize, k: Option<&Injected>| {
        // One key's pane update on the UI side, where the work for it starts.
        keitora_probe_counters::zone!("keitora.input_handoff");
        if let Some(&ch) = keys.get(i) {
            pane.update(cx, |p, cx| probe.type_key(p, i, ch, k, cx));
        }
    };
    match opts.injector {
        InjectorChoice::Gpui => {
            for i in 0..keys.len() {
                let due = t0 + KEY_INTERVAL * u32::try_from(i).unwrap_or(u32::MAX);
                if let Some(wait) = due.checked_duration_since(Instant::now()) {
                    sleep(cx, wait).await;
                }
                release(cx, i, None);
            }
        }
        InjectorChoice::Hires => {
            // The thread stamps each key as it wakes; the key then takes the same
            // path into the pane as a GPUI-timer key.
            let due = inject::schedule(SEED.wrapping_add(u64::from(repeat)), keys.len());
            let (tx, rx) = async_channel::unbounded::<Injected>();
            match inject::spawn(due, move |k| tx.send_blocking(k).is_ok()) {
                Ok(handle) => {
                    while let Ok(k) = rx.recv().await {
                        if k.index >= keys.len() {
                            break;
                        }
                        release(cx, k.index, Some(&k));
                    }
                    match handle.join() {
                        Ok(Ok(_)) => {}
                        Ok(Err(e)) => injector_error = Some(e),
                        Err(_) => injector_error = Some("injector thread panicked".into()),
                    }
                }
                Err(e) => injector_error = Some(format!("injector thread: {e}")),
            }
        }
    }
    let typed = Instant::now();
    let done = wait_for(cx, wake, DROP_TIMEOUT + Duration::from_millis(500), |_| {
        probe.tick(Instant::now())
    })
    .await;
    // The last echoes still need their paint stamps.
    let painted = wait_for(cx, wake, PAINT_TIMEOUT, |_| probe.all_painted()).await;
    probe.tick(Instant::now());
    pane.update(cx, |p, _| p.unobserve(&hooked));
    let run = probe.take();
    let Some((run, trace)) = run else {
        let r = latency_result(
            "typing",
            repeat,
            &BTreeMap::new(),
            Some("typing state lost".into()),
        );
        return (r, BTreeMap::new());
    };
    let mut samples = run.hops();
    samples.extend(trace.hops(run.records()));
    let dropped = run.dropped();
    let flagged = if let Some(e) = injector_error {
        Some(format!("injector failed: {e}"))
    } else if dropped > 0 {
        Some(format!("{dropped} of {} keys dropped", keys.len()))
    } else if !done {
        Some("timed out waiting for echoes".into())
    } else if !painted {
        Some(format!(
            "echoes not all painted within {} ms",
            PAINT_TIMEOUT.as_millis()
        ))
    } else {
        None
    };
    let unpainted = run
        .records()
        .iter()
        .filter(|k| k.applied.is_some() && k.painted.is_none())
        .count();
    let mut r = latency_result("typing", repeat, &samples, flagged);
    r.values.insert("keys".into(), keys.len() as f64);
    r.values.insert("echoed".into(), run.echoed() as f64);
    r.values.insert("dropped".into(), dropped as f64);
    r.values
        .insert("echoed_not_painted".into(), unpainted as f64);
    r.values
        .insert("typing_ms".into(), ms(typed.saturating_duration_since(t0)));
    r.values.insert("wrap_keys".into(), run.wraps() as f64);
    for (name, res) in [
        ("timer_resolution_ms_before", timer_before),
        ("timer_resolution_ms_after", inject::timer_resolution()),
    ] {
        if let Some((current, _, _)) = res {
            r.values.insert(name.into(), current);
        }
    }
    eprintln!(
        "keitora-harness: typing repeat {repeat}: {} echoed, {dropped} dropped, t0_to_painted p50 {:.1} ms",
        run.echoed(),
        r.hops.get("t0_to_painted").map_or(0.0, |s| s.p50)
    );
    (r, samples)
}

/// The run's environment, as the spike recorded it.
async fn typing_env(
    handle: AnyWindowHandle,
    opts: &DriveOptions,
    grid: &str,
    shell: &Entity<FocusShell>,
    cx: &mut AsyncApp,
) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert(
        "present".into(),
        shell.read_with(cx, |s, _| s.present_name()).into(),
    );
    let gpu = cx
        .update_window(handle, |_, window, _| window.gpu_specs())
        .ok()
        .flatten();
    if let Some(g) = gpu {
        env.insert("gpu".into(), g.device_name);
        env.insert("gpu_driver".into(), g.driver_name);
        env.insert("gpu_software".into(), g.is_software_emulated.to_string());
    }
    match opts.terminals {
        TerminalsChoice::Mock | TerminalsChoice::Managed => {}
        TerminalsChoice::IsolatedPatched => {
            let start = shell.read_with(cx, |s, _| s.server_start());
            let field = |k: &str| {
                start
                    .as_ref()
                    .and_then(|v| v.get(k))
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .unwrap_or_else(|| "?".into())
            };
            env.insert(
                "herdr_version".into(),
                format!("{} (patched)", field("version")),
            );
            env.insert("herdr_server_vars".into(), field("server_vars"));
        }
    }
    env.insert("load_panes".into(), opts.load_panes.to_string());
    env.insert("pane_agent".into(), value_name(opts.pane_agent));
    env.insert("scenario".into(), opts.scenario.clone());
    let rail = shell.read_with(cx, |s, _| s.rail().clone());
    let expanded = rail.read_with(cx, |r, cx| {
        r.model()
            .read(cx)
            .store()
            .props()
            .iter()
            .filter(|p| p.expanded)
            .count()
    });
    env.insert("expanded_groups".into(), expanded.to_string());
    env.insert("screen".into(), value_name(opts.screen));
    env.insert("terminals".into(), opts.terminals_name().into());
    env.insert("injector".into(), value_name(opts.injector));
    if let Some((current, finest, coarsest)) = inject::timer_resolution() {
        env.insert(
            "timer_resolution_ms".into(),
            format!("{current} (finest {finest}, coarsest {coarsest})"),
        );
    }
    env.insert("gpui_kit_version".into(), "0.11.0".into());
    env.insert("alacritty_terminal_version".into(), "0.26.0".into());
    env.insert(
        "profile".into(),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
        .into(),
    );
    env.insert(
        "inactive_frame_throttle".into(),
        "off (unattended runs)".into(),
    );
    env.insert("view".into(), "focus (rail live, mock ticker)".into());
    let panes = shell.read_with(cx, |s, _| s.lanes().len());
    env.insert("panes".into(), panes.to_string());
    env.insert("keys_per_run".into(), opts.keys.to_string());
    if let Ok(c) = std::thread::available_parallelism() {
        env.insert("logical_cpus".into(), c.to_string());
    }
    env.insert("visible_grid".into(), grid.to_string());
    env
}

// ── The smoke ────────────────────────────────────────────────────────────────

/// One lane's steps: type, paste, print some history, page up (the pill shows),
/// then jump back to live; the first lane then runs [`select_search`].
async fn smoke_lane(
    handle: AnyWindowHandle,
    shell: &Entity<FocusShell>,
    n: usize,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Value {
    let mut report = smoke_steps(handle, shell, n, wake, cx).await;
    // The first lane also selects, searches, hovers a link and checks the modes.
    if n == 1 && report["ready"] == json!(true) {
        if let Some(pane) = ready_pane(shell, wake, cx, START_TIMEOUT).await {
            let real = shell.read_with(cx, |s, _| s.mock().is_none());
            report["select_search"] = select_search::run(handle, real, &pane, wake, cx).await;
        } else {
            report["select_search"] = json!({ "ok": false, "why": "no prompt" });
        }
    }
    report
}

async fn smoke_steps(
    handle: AnyWindowHandle,
    shell: &Entity<FocusShell>,
    n: usize,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Value {
    let Some(pane) = ready_pane(shell, wake, cx, START_TIMEOUT).await else {
        return json!({ "lane": n, "ready": false });
    };
    let typed_line = format!("smoke typed {n}");
    pane.update(cx, |p, cx| p.send_text(&format!("echo {typed_line}\r"), cx));
    let typed = wait_for(cx, wake, Duration::from_secs(5), |cx| {
        shows(&pane, cx, &typed_line)
    })
    .await;
    let pasted_line = format!("smoke pasted {n}");
    pane.update(cx, |p, cx| {
        p.paste_text(&format!("echo {pasted_line}\nrem second line\n"), cx)
    });
    let pasted = wait_for(cx, wake, Duration::from_secs(5), |cx| {
        shows(&pane, cx, &pasted_line)
    })
    .await;
    // Enough history to page through.
    let mock = shell.read_with(cx, |s, _| s.mock().cloned());
    let lane = pane.read_with(cx, |p, _| p.lane().to_string());
    match &mock {
        Some(m) => {
            let rows: Vec<String> = (1..=80).map(|i| format!("row {i}")).collect();
            let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
            m.push_output(&lane, &refs);
        }
        None => {
            pane.update(cx, |p, cx| {
                p.send_text("for /l %i in (1,1,80) do @echo row %i\r", cx)
            });
        }
    }
    let history = wait_for(cx, wake, Duration::from_secs(10), |cx| {
        shows(&pane, cx, "row 80")
    })
    .await;
    pane.update(cx, |p, cx| p.page_scroll(ScrollDirection::Up, cx));
    let pill = wait_for(cx, wake, Duration::from_secs(3), |cx| {
        pane.read_with(cx, |p, _| p.live_pill())
    })
    .await;
    let _ = cx.update_window(handle, |_, window, cx| {
        pane.update(cx, |p, cx| p.jump_to_live(window, cx))
    });
    let back = wait_for(cx, wake, Duration::from_secs(3), |cx| {
        pane.read_with(cx, |p, _| !p.live_pill()) && shows(&pane, cx, "row 80")
    })
    .await;
    json!({
        "lane": n,
        "ready": true,
        "typed": typed,
        "pasted": pasted,
        "history": history,
        "scrolled_pill": pill,
        "back_to_live": back,
    })
}

/// Start `smoke`.
pub fn start_smoke(
    handle: AnyWindowHandle,
    shell: Entity<FocusShell>,
    opts: DriveOptions,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        if let Some(e) = shell.read_with(cx, |s, _| s.stage_error().map(str::to_string)) {
            eprintln!("keitora-harness: smoke: the stage is in its error state: {e}");
            FAILED.store(true, Ordering::SeqCst);
            write_report(
                &opts,
                &json!({ "terminals": opts.terminals_name(), "stage_error": e, "clean": false }),
                Since::ProcessStart,
            );
            finish(&shell, cx);
            return;
        }
        let stock = if opts.herdr() {
            match stock_recorded(shell.read_with(cx, |s, _| s.server_start()).as_ref()) {
                Ok(stock) => stock,
                Err(e) => {
                    eprintln!("keitora-harness: smoke: {e}");
                    FAILED.store(true, Ordering::SeqCst);
                    finish(&shell, cx);
                    return;
                }
            }
        } else {
            false
        };
        let before = if opts.herdr() {
            match pane_list(cx, stock).await {
                Ok(l) => Some(l),
                Err(e) => {
                    eprintln!("keitora-harness: smoke: no pane list before the run: {e}");
                    FAILED.store(true, Ordering::SeqCst);
                    finish(&shell, cx);
                    return;
                }
            }
        } else {
            None
        };
        let wake = Wake::new(&shell, cx);
        let mut lanes = Vec::new();
        for n in 1..=2 {
            if n > 1 {
                let rail = shell.read_with(cx, |s, _| s.rail().clone());
                rail.update(cx, |r, cx| r.select_by_number(n, cx));
            }
            lanes.push(smoke_lane(handle, &shell, n, &wake, cx).await);
        }
        let opened = shell.read_with(cx, |s, _| s.lanes().len());
        // Closing the panes drops the source, which closes every Scratch pane.
        shell.update(cx, |s, cx| s.shutdown(cx));
        let extras_ok = lanes.iter().all(|l| {
            l.get("select_search")
                .is_none_or(|s| s["ok"] == json!(true))
        });
        let steps_ok = extras_ok
            && lanes.iter().all(|l| {
                [
                    "ready",
                    "typed",
                    "pasted",
                    "history",
                    "scrolled_pill",
                    "back_to_live",
                ]
                .iter()
                .all(|k| l[*k] == json!(true))
            });
        let mut report = json!({
            "terminals": opts.terminals_name(),
            "lanes": lanes,
            "panes_opened": opened,
            "steps_ok": steps_ok,
        });
        let mut clean = steps_ok;
        if opts.terminals == TerminalsChoice::IsolatedPatched {
            // The panes ran on the private server: the shutdown above tore it down.
            match shell.read_with(cx, |s, _| s.server_report()) {
                Some(r) => {
                    clean &= r.clean;
                    report["private_server"] = r.json;
                }
                None => {
                    clean = false;
                    report["private_server"] = json!("no teardown report");
                }
            }
            match (before, pane_list(cx, stock).await) {
                (Some(before), Ok(after)) => {
                    let (accounting, untouched) =
                        live_accounting(before.as_deref(), after.as_deref());
                    clean &= untouched;
                    report["live_accounting"] = accounting;
                }
                (_, after) => {
                    clean = false;
                    report["accounting_error"] =
                        json!(format!("live pane list after: {:?}", after.err()));
                }
            }
        }
        report["clean"] = json!(clean);
        if !clean {
            FAILED.store(true, Ordering::SeqCst);
        }
        write_report(&opts, &report, Since::ProcessStart);
        cx.update(|cx| cx.quit());
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An isolated run's panes live under the private servers' perf root, never the
    /// Scratch root: the report names that root and scrubs paths under it.
    #[test]
    fn the_run_root_follows_the_terminals() {
        let iso = run_root(TerminalsChoice::IsolatedPatched);
        assert_eq!(iso, std::env::temp_dir().join(keitora_probe::PERF_DIR));
        assert_eq!(run_root(TerminalsChoice::Mock), scratch_root());
        let scrubber = report_scrubber(TerminalsChoice::IsolatedPatched);
        let pane = iso.join("1700000000-42").join("scratch").join("1");
        let text = scrubber.scrub_str(&pane.to_string_lossy());
        assert!(
            text.starts_with(keitora_probe::scrub::ROOT_PLACEHOLDER),
            "{text}"
        );
    }

    #[test]
    fn live_accounting_reports_an_absent_stock_server_and_fails_one_that_comes_or_goes() {
        let pane = |id: &str| PaneInfo {
            workspace_id: format!("w{id}"),
            pane_id: id.into(),
            terminal_id: format!("t{id}"),
            cwd: Some(r"D:\repos\proj".into()),
        };
        let panes = vec![pane("1"), pane("2")];
        // No stock server either side: nulls, stock_absent, clean.
        let (json, clean) = live_accounting(None, None);
        assert!(clean);
        assert_eq!(json["stock_absent"], json!(true));
        assert_eq!(json["live_panes_before"], Value::Null);
        assert_eq!(json["live_panes_after"], Value::Null);
        assert_eq!(json["untouched"], json!(true));
        // A stock server both sides: the pane diff decides.
        let (json, clean) = live_accounting(Some(&panes), Some(&panes));
        assert!(clean);
        assert_eq!(json["stock_absent"], json!(false));
        assert_eq!(json["live_panes_before"], json!(2));
        let (json, clean) = live_accounting(Some(&panes), Some(&panes[..1]));
        assert!(!clean);
        assert_eq!(json["missing"], json!(1));
        // A stock server that appears or goes during the run is not clean.
        let (json, clean) = live_accounting(None, Some(&panes));
        assert!(!clean, "{json}");
        let (json, clean) = live_accounting(Some(&panes), None);
        assert!(!clean, "{json}");
    }

    /// The smoke's stock pane accounting follows the guards' own stock decision, as the
    /// private server's start records it; a start that records none fails closed.
    #[test]
    fn the_stock_pane_accounting_follows_the_guards_recorded_decision() {
        let start =
            |absent: Value| json!({ "server": "private patched herdr", "stock_absent": absent });
        assert_eq!(stock_recorded(Some(&start(json!(false)))), Ok(true));
        assert_eq!(stock_recorded(Some(&start(json!(true)))), Ok(false));
        for doubtful in [None, Some(json!({})), Some(start(json!("no")))] {
            assert!(stock_recorded(doubtful.as_ref()).is_err(), "{doubtful:?}");
        }
    }

    #[test]
    fn only_a_prompt_timeout_says_the_pane_never_reached_a_prompt() {
        assert_eq!(no_pane_note(&NoPane::LoadFailed), None);
        assert_eq!(
            no_pane_note(&NoPane::NoPrompt).as_deref(),
            Some("the shown pane never reached a bare prompt")
        );
        let e = no_pane_note(&NoPane::StageError("gone".into())).unwrap();
        assert!(e.contains("error state: gone") && !e.contains("bare prompt"));
    }

    #[test]
    fn pointer_over_pane_flag_sets_values_without_a_window() {
        // Without the flag nothing is parked, so no pointer is over the pane.
        assert_eq!(pointer_target(false, 220, 70), None);
        // With it, the centre of the dense fill: below the prompt rows, mid-width.
        let (col, row) = pointer_target(true, 220, 70).unwrap();
        assert_eq!(col, 110);
        assert!(row >= usize::from(PROMPT_ROWS) && row < 70, "{row}");
        assert_eq!(row, (usize::from(PROMPT_ROWS) + 70) / 2);
        // The pooled values say whether it was parked, and the rescans per second.
        let quiet = ExtraValues {
            keys: 300,
            seconds: 20.0,
            ..ExtraValues::default()
        };
        let v = quiet.values();
        assert_eq!(v["pointer_over_pane"], 0.0);
        assert_eq!(v["link_row_scans_per_s"], 0.0);
        let hover = ExtraValues {
            pointer_over_pane: true,
            link_row_scans: 1_200,
            keys: 300,
            rows_rebuilt: 450,
            seconds: 20.0,
            grid: Some((220, 70)),
            load_panes: 3,
            load_frames: 1_800,
        };
        let v = hover.values();
        assert_eq!(v["pointer_over_pane"], 1.0);
        assert_eq!(v["link_row_scans_per_s"], 60.0);
        assert_eq!(v["rows_rebuilt_per_key"], 1.5);
        assert_eq!((v["grid_cols"], v["grid_rows"]), (220.0, 70.0));
        assert_eq!((v["load_panes"], v["load_frames"]), (3.0, 1_800.0));
        // No keys typed: no per-key number at all, rather than a division by zero.
        assert!(!ExtraValues::default()
            .values()
            .contains_key("rows_rebuilt_per_key"));
    }

    #[test]
    fn load_label_writes_env_load_profile_and_null_without() {
        let report = || json!({ "app": "keitora-harness", "env": { "load_panes": "0" } });
        let mut with = report();
        with_load_profile(&mut with, Some("cpu:16"));
        assert_eq!(with["env"]["load_profile"], json!("cpu:16"));
        assert_eq!(with["env"]["load_panes"], json!("0"));
        let mut without = report();
        with_load_profile(&mut without, None);
        let env = without["env"].as_object().unwrap();
        assert!(env.contains_key("load_profile"), "{without}");
        assert!(env["load_profile"].is_null(), "{without}");
    }

    #[test]
    fn load_cmd_is_a_bounded_plain_cmd_loop() {
        let c = load_cmd(31, 20_004);
        assert!(c.ends_with('\r'));
        assert_eq!(c.matches('\r').count(), 1);
        assert!(c.starts_with("(for /l %i in (1,1,31) do "));
        // The end marker runs once, after the parenthesised loop, and the echoed
        // command line never shows the marker itself.
        assert!(c.ends_with(")) & echo LOAD_DONE_^20004\r"));
        assert!(!c.contains(&load_done_marker(20_004)));
        assert_eq!(c.matches('(').count(), c.matches(')').count());
        assert_eq!(load_done_marker(7), "LOAD_DONE_7");
        assert!(!c.contains('\\') && !c.contains(':'));
        assert!(c.contains(&format!(
            "@echo {}",
            LOAD_FIRST_LINE.replace("1.1", "%i.%j")
        )));
        // 500 keys type in about 29 s; the loop covers that plus the lead-in.
        assert_eq!(load_rounds(500), 31);
        assert_eq!(load_rounds(0), 2);
    }
}
