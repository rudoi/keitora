//! The focus view's probe hooks for its scripted runs (a `--features perf` build, and
//! tests): what wakes a run's waits ([`Wake`]: the shell's notifies and any pane's changes,
//! shown or hidden), the waits on the shown pane and a lane, the typing probe hooked into a
//! pane ([`TypingProbe`]), and the load panes a typing run keeps printing beside it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{AsyncApp, Context, Entity, Subscription};
use keitora_probe::inject::{self, Injected};
use keitora_probe::typing::{GridPos, TypingRun};
use keitora_terminal::model::TermModel;
use keitora_terminal::pane_status::Status;

use super::frame_trace::{DrawStamps, FrameTrace};
use super::pane::{PaneObserver, TerminalPane};
use super::FocusShell;
use crate::store::stage_lane;

/// How long the shown pane may take to be created and pass its ready gate.
pub const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a lane in another project may take to show once selected.
pub const SWITCH_TIMEOUT: Duration = Duration::from_secs(5);

/// Sends a wake on any change of a pane it is hooked into.
struct Waker(async_channel::Sender<()>);

impl PaneObserver for Waker {
    fn changed(&self) {
        let _ = self.0.try_send(());
    }
    fn painted(&self, _: u64, _: Instant) {
        let _ = self.0.try_send(());
    }
}

/// What wakes a drive's waits: the shell's notifies (a lane shown, a pane made) and
/// any change in any of its panes, shown or hidden, a paint stamp included.
pub struct Wake {
    rx: async_channel::Receiver<()>,
    _shell: Subscription,
}

impl Wake {
    pub fn new(shell: &Entity<FocusShell>, cx: &mut AsyncApp) -> Self {
        let (tx, rx) = async_channel::bounded(1);
        let waker: Rc<dyn PaneObserver> = Rc::new(Waker(tx.clone()));
        shell.update(cx, |s, cx| s.observe_panes(waker, cx));
        let sub = cx.update(|cx| {
            cx.observe(shell, move |_, _| {
                let _ = tx.try_send(());
            })
        });
        Self { rx, _shell: sub }
    }
}

/// Wait until `done` holds, checking it on every wake and once more when `timeout`
/// (on the executor's clock) has passed.
pub async fn wait_for(
    cx: &mut AsyncApp,
    wake: &Wake,
    timeout: Duration,
    mut done: impl FnMut(&mut AsyncApp) -> bool,
) -> bool {
    let exec = cx.background_executor().clone();
    let end = exec.now() + timeout;
    loop {
        if done(cx) {
            return true;
        }
        let now = exec.now();
        if now >= end {
            return false;
        }
        let woken = std::pin::pin!(wake.rx.recv());
        futures::future::select(woken, exec.timer(end - now)).await;
    }
}

pub fn shown(shell: &Entity<FocusShell>, cx: &mut AsyncApp) -> Option<Entity<TerminalPane>> {
    shell.read_with(cx, |s, _| s.visible_pane().cloned())
}

/// Where typing would start: the cursor right after a prompt (`>`) that ends its
/// row, with nothing typed after it.
pub fn typing_start(model: &TermModel) -> Option<GridPos> {
    let (row, col) = model.cursor();
    let text = model.row_text(row);
    (text.ends_with('>') && col == text.chars().count()).then_some(GridPos { row, col })
}

#[cfg(feature = "perf")]
pub fn at_prompt(pane: &Entity<TerminalPane>, cx: &mut AsyncApp) -> bool {
    pane.read_with(cx, |p, _| typing_start(p.model()).is_some())
}

/// The shown pane once it runs and sits at a bare prompt.
pub async fn ready_pane(
    shell: &Entity<FocusShell>,
    wake: &Wake,
    cx: &mut AsyncApp,
    timeout: Duration,
) -> Option<Entity<TerminalPane>> {
    let mut found = None;
    wait_for(cx, wake, timeout, |cx| {
        found = shown(shell, cx).filter(|p| {
            p.read_with(cx, |p, _| {
                p.status() == Status::Running && typing_start(p.model()).is_some()
            })
        });
        found.is_some()
    })
    .await;
    found
}

/// Select `project`/`worktree` and wait for its lane (`key`) to show.
pub async fn show_lane(
    shell: &Entity<FocusShell>,
    wake: &Wake,
    (project, worktree): (&str, &str),
    cx: &mut AsyncApp,
) -> bool {
    let rail = shell.read_with(cx, |s, _| s.rail().clone());
    rail.update(cx, |r, cx| r.select_lane(project, worktree, cx));
    let want = format!("{project}/{worktree}");
    wait_for(cx, wake, SWITCH_TIMEOUT, |cx| {
        shell.read_with(cx, |s, _| {
            s.target().lane.as_ref().is_some_and(|l| l.key == want)
        })
    })
    .await
}

// ── The typing probe ─────────────────────────────────────────────────────────

/// The typing latency run on one pane, hooked in as a [`PaneObserver`]: the frames
/// read and applied, the stdin write of the key being typed, and the paints.
#[derive(Default)]
pub struct TypingProbe {
    run: RefCell<Option<ProbeRun>>,
    /// The key whose stdin write is being stamped.
    typing: Cell<Option<usize>>,
}

/// A typing run in progress: its keys, and where each echo's UI hop went.
struct ProbeRun {
    keys: TypingRun,
    trace: FrameTrace,
}

impl PaneObserver for TypingProbe {
    fn frame_read(&self, read_at: Instant) {
        if let Some(run) = self.run.borrow_mut().as_mut() {
            run.keys.frame_read(read_at);
        }
    }

    fn model_applied(&self, model: &TermModel, at: Instant, version: u64) {
        if let Some(run) = self.run.borrow_mut().as_mut() {
            run.keys.model_applied(model, at, version);
        }
    }

    fn stamps_paints(&self) -> bool {
        self.run.borrow().is_some()
    }

    fn painted(&self, version: u64, t: Instant) {
        if let Some(run) = self.run.borrow_mut().as_mut() {
            run.keys.painted(version, t);
        }
    }

    fn pump_woke(&self, at: Instant) {
        if let Some(run) = self.run.borrow_mut().as_mut() {
            run.trace.pump_woke(at);
        }
    }

    fn drawn(&self, stamps: &DrawStamps) {
        if let Some(run) = self.run.borrow_mut().as_mut() {
            run.trace.drawn(*stamps);
        }
    }

    fn input_written(&self) {
        let Some(i) = self.typing.get() else {
            return;
        };
        if let Some(run) = self.run.borrow_mut().as_mut() {
            let s = inject::now();
            run.keys.stdin_written(i, s.at);
            run.keys.stdin_phase(i, inject::phase_of(s));
        }
    }
}

impl TypingProbe {
    pub fn begin(&self, keys: TypingRun) {
        *self.run.borrow_mut() = Some(ProbeRun {
            keys,
            trace: FrameTrace::default(),
        });
    }

    /// Type key `i` of the run through the pane's text path (the one a `WM_CHAR` or
    /// an IME commit takes). `injected` carries the key's `t0` when the injector
    /// thread stamped it; otherwise it is stamped here. The stdin write is stamped
    /// as it happens ([`PaneObserver::input_written`]).
    pub fn type_key(
        &self,
        pane: &mut TerminalPane,
        i: usize,
        ch: char,
        injected: Option<&Injected>,
        cx: &mut Context<TerminalPane>,
    ) {
        if !pane.input_allowed() {
            return;
        }
        if let Some(run) = self.run.borrow_mut().as_mut() {
            match injected {
                Some(k) => {
                    run.keys.key_injected(i, k.at);
                    run.keys.inject_phase(i, k.phase, Some(k.late_ms));
                }
                None => {
                    let s = inject::now();
                    run.keys.key_injected(i, s.at);
                    run.keys.inject_phase(i, inject::phase_of(s), None);
                }
            }
        }
        let mut buf = [0u8; 4];
        self.typing.set(Some(i));
        pane.send_text(ch.encode_utf8(&mut buf), cx);
        self.typing.set(None);
    }

    /// Mark keys past the drop timeout; whether every key is echoed or dropped.
    pub fn tick(&self, now: Instant) -> bool {
        self.run.borrow_mut().as_mut().is_none_or(|run| {
            run.keys.tick(now);
            run.keys.is_done()
        })
    }

    /// Every echo applied so far has been painted.
    pub fn all_painted(&self) -> bool {
        self.run
            .borrow()
            .as_ref()
            .is_none_or(|run| run.keys.all_painted())
    }

    /// The run's keys and its frame trace.
    pub fn take(&self) -> Option<(TypingRun, FrameTrace)> {
        self.run.borrow_mut().take().map(|r| (r.keys, r.trace))
    }
}

/// Whether the pane's screen has a row starting with `marker`.
#[cfg(feature = "perf")]
pub fn has_row(pane: &Entity<TerminalPane>, cx: &mut AsyncApp, marker: &str) -> bool {
    pane.read_with(cx, |p, _| p.model().find_output_row(marker).is_some())
}

/// Open the load panes on other lanes that can run a shell, across every group,
/// skipping a terminated lane (it waits for Launch) and one with no pane (a missing
/// worktree); each must reach a bare prompt. Then the typed lane is shown again.
/// Hidden panes keep parsing, so their loops run while the typed lane is shown.
///
/// A lane in another project that does not show in time is given up on: the typed
/// lane is selected again first, so a switch that lands late cannot take a pane slot
/// (and evict a load pane) behind the run's back.
pub async fn open_load_panes(
    shell: &Entity<FocusShell>,
    n: usize,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Result<Vec<Entity<TerminalPane>>, String> {
    let rail = shell.read_with(cx, |s, _| s.rail().clone());
    let typed = shell
        .read_with(cx, |s, _| s.target().lane.clone())
        .ok_or("no lane is shown to type into")?;
    // Only lanes that open a running pane: selecting a terminated or missing one
    // would still take a pane slot and evict a load pane past the cap.
    let typed_key = typed.key.as_str();
    let lanes: Vec<(String, String)> = rail.read_with(cx, |r, _| {
        r.store()
            .props()
            .iter()
            .flat_map(|p| {
                let group = &p.group;
                group.lanes.iter().filter_map(move |l| {
                    let lane = stage_lane(group, Some(&l.name))?;
                    (!lane.terminated && lane.key != typed_key)
                        .then_some((lane.project, lane.worktree))
                })
            })
            .collect()
    });
    let typed_lane = (typed.project.as_str(), typed.worktree.as_str());
    let mut panes = Vec::new();
    for (key, name) in lanes {
        if panes.len() == n {
            break;
        }
        // A lane in another project shows once that project has switched in.
        if !show_lane(shell, wake, (&key, &name), cx).await {
            if !show_lane(shell, wake, typed_lane, cx).await {
                return Err(format!(
                    "{key}/{name} did not show, and then the typed lane did not either"
                ));
            }
            continue;
        }
        let lane = shell.read_with(cx, |s, _| s.target().lane.clone());
        let Some(lane) = lane.filter(|l| !l.terminated && l.key != typed.key) else {
            continue;
        };
        let pane = ready_pane(shell, wake, cx, START_TIMEOUT)
            .await
            .ok_or_else(|| format!("the load pane on {} never reached a bare prompt", lane.key))?;
        panes.push(pane);
    }
    if !show_lane(shell, wake, typed_lane, cx).await {
        return Err("the typed lane did not show again".into());
    }
    if panes.len() < n {
        return Err(format!("only {} lanes could take a load pane", panes.len()));
    }
    Ok(panes)
}

/// Whether any row of the pane's screen reads `text` (trimmed).
#[cfg(feature = "perf")]
pub fn shows(pane: &Entity<TerminalPane>, cx: &mut AsyncApp, text: &str) -> bool {
    pane.read_with(cx, |p, _| {
        let m = p.model();
        (0..usize::from(m.size().1)).any(|r| m.row_text(r).trim_end() == text)
    })
}
