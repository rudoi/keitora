//! The focus view's probe hooks for its scripted runs (a `--features perf` build, and
//! tests): what wakes a run's waits ([`Wake`]: the shell's notifies and any pane's changes,
//! shown or hidden), the waits on the shown pane and a lane, the typing probe hooked into a
//! pane ([`TypingProbe`]), the lane switch's click-to-paint probe ([`SwitchProbe`]), and the
//! load panes a typing run keeps printing beside it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{AsyncApp, Context, Entity, Subscription};
use keitora_probe::inject::{self, Injected};
use keitora_probe::typing::{GridPos, TypingRun};
use keitora_term::model::TermModel;
use keitora_terminal::pane_status::Status;

use super::frame_trace::{DrawStamps, FrameTrace};
use super::pane::{PaneObserver, TerminalPane};
use super::FocusShell;
use crate::store::{stage_lane, GroupProps};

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

/// Whether `model` shows a row with `marker` and sits at a bare prompt: [`has_row`] and
/// [`at_prompt`] on a model, for an observer that sees it applied.
#[cfg(feature = "perf")]
pub fn shows_at_prompt(model: &TermModel, marker: &str) -> bool {
    model.find_output_row(marker).is_some() && typing_start(model).is_some()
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
    let model = shell.read_with(cx, |s, _| s.model().clone());
    model.update(cx, |m, cx| m.select_lane(project, worktree, cx));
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

// ── The switch probe ─────────────────────────────────────────────────────────

/// One lane switch, timed from the click (`stamp 1`) to the target's first paint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwitchSample {
    /// To the frame callback after the target's first stamped paint.
    pub to_painted: Duration,
    /// To that paint's draw going through `Present`, when it was stamped.
    pub to_presented: Option<Duration>,
}

/// The switch probe's decisions, with no pane or window: armed at the click, it takes the
/// first paint that shows the target. A warm target already sits at its prompt, so its
/// first paint counts; a cold one counts from the first version at its prompt on.
#[derive(Debug, Default)]
pub struct SwitchStamps {
    /// The click, while armed.
    clicked: Option<Instant>,
    warm: bool,
    /// The first model version at a bare prompt since the click.
    prompt_version: Option<u64>,
    /// Stamped draws since the click: `(version, presented)`, in order.
    draws: Vec<(u64, Option<Instant>)>,
    /// The first eligible paint: `(version, t)`.
    painted: Option<(u64, Instant)>,
}

impl SwitchStamps {
    /// Arm for one switch clicked at `clicked`, to a `warm` (already held) target.
    pub fn arm(&mut self, clicked: Instant, warm: bool) {
        *self = SwitchStamps {
            clicked: Some(clicked),
            warm,
            ..SwitchStamps::default()
        };
    }

    pub fn armed(&self) -> bool {
        self.clicked.is_some()
    }

    fn counts(&self, version: u64) -> bool {
        self.warm || self.prompt_version.is_some_and(|p| version >= p)
    }

    /// Whether an applied model's prompt state still matters: armed, with no prompt seen.
    pub fn wants_prompt(&self) -> bool {
        self.armed() && self.prompt_version.is_none()
    }

    /// A model was applied at `version`; `at_prompt` when it shows a bare prompt.
    pub fn model_applied(&mut self, at_prompt: bool, version: u64) {
        if self.wants_prompt() && at_prompt {
            self.prompt_version = Some(version);
        }
    }

    /// A stamped draw of `version` went through `Present` at `presented`. Draws come
    /// before the frame callback that stamps their paint.
    pub fn drawn(&mut self, version: u64, presented: Option<Instant>) {
        if self.armed() && self.painted.is_none() && self.counts(version) {
            self.draws.push((version, presented));
        }
    }

    /// Model `version` reached the screen at `t`.
    pub fn painted(&mut self, version: u64, t: Instant) {
        if self.armed() && self.painted.is_none() && self.counts(version) {
            self.painted = Some((version, t));
        }
    }

    /// The switch's times, once its target has painted.
    pub fn sample(&self) -> Option<SwitchSample> {
        let clicked = self.clicked?;
        let (version, t) = self.painted?;
        let presented = self
            .draws
            .iter()
            .find(|(v, _)| *v == version)
            .and_then(|(_, p)| *p);
        Some(SwitchSample {
            to_painted: t.saturating_duration_since(clicked),
            to_presented: presented.map(|p| p.saturating_duration_since(clicked)),
        })
    }
}

/// The lane switch probe, hooked into every pane (`FocusShell::observe_panes`, so a pane a
/// cold switch opens is covered): paints are stamped only while it is armed.
#[derive(Default)]
#[cfg_attr(not(feature = "perf"), allow(dead_code))]
pub struct SwitchProbe {
    stamps: RefCell<SwitchStamps>,
}

#[cfg_attr(not(feature = "perf"), allow(dead_code))]
impl SwitchProbe {
    /// Arm for one switch: take this right before the click.
    pub fn arm(&self, clicked: Instant, warm: bool) {
        self.stamps.borrow_mut().arm(clicked, warm);
    }

    /// The switch's times so far (`None` until the target painted).
    pub fn sample(&self) -> Option<SwitchSample> {
        self.stamps.borrow().sample()
    }

    /// Stop stamping until the next switch.
    pub fn disarm(&self) {
        *self.stamps.borrow_mut() = SwitchStamps::default();
    }
}

impl PaneObserver for SwitchProbe {
    fn model_applied(&self, model: &TermModel, _at: Instant, version: u64) {
        // Reading the prompt allocates the row's text: skip it when the answer can't count.
        if !self.stamps.borrow().wants_prompt() {
            return;
        }
        let at_prompt = typing_start(model).is_some();
        self.stamps.borrow_mut().model_applied(at_prompt, version);
    }

    fn stamps_paints(&self) -> bool {
        self.stamps.borrow().armed()
    }

    fn painted(&self, version: u64, t: Instant) {
        self.stamps.borrow_mut().painted(version, t);
    }

    fn drawn(&self, stamps: &DrawStamps) {
        self.stamps
            .borrow_mut()
            .drawn(stamps.version, stamps.presented);
    }
}

/// Whether the pane's screen has a row starting with `marker`.
#[cfg(feature = "perf")]
pub fn has_row(pane: &Entity<TerminalPane>, cx: &mut AsyncApp, marker: &str) -> bool {
    pane.read_with(cx, |p, _| p.model().find_output_row(marker).is_some())
}

/// The lanes a run may open a pane on, in rail order, as `(project, worktree)`: every
/// available lane of every group but the shown one, skipping a terminated lane (it waits
/// for Launch) and one with no pane (a missing worktree). Selecting either would still
/// take a pane slot and evict a held pane past the cap.
pub fn eligible_lanes(shell: &Entity<FocusShell>, cx: &mut AsyncApp) -> Vec<(String, String)> {
    let rail = shell.read_with(cx, |s, _| s.rail().clone());
    let shown = shell.read_with(cx, |s, _| s.target().lane.as_ref().map(|l| l.key.clone()));
    rail.read_with(cx, |r, cx| {
        eligible_in(r.model().read(cx).store().props(), shown.as_deref())
    })
}

/// [`eligible_lanes`] over given groups, `shown` being the shown lane's key.
pub fn eligible_in(groups: &[GroupProps], shown: Option<&str>) -> Vec<(String, String)> {
    groups
        .iter()
        .flat_map(|p| {
            let group = &p.group;
            group.lanes.iter().filter_map(move |l| {
                let lane = stage_lane(group, Some(&l.name))?;
                (!lane.terminated && Some(lane.key.as_str()) != shown)
                    .then_some((lane.project, lane.worktree))
            })
        })
        .collect()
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
    let typed = shell
        .read_with(cx, |s, _| s.target().lane.clone())
        .ok_or("no lane is shown to type into")?;
    let lanes = eligible_lanes(shell, cx);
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

#[cfg(test)]
mod switch_tests {
    use super::*;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn switch_probe_stamps_first_painted_after_prompt() {
        let b = Instant::now();
        let mut s = SwitchStamps::default();
        // Not armed: nothing counts.
        s.painted(1, at(b, 1));
        assert!(s.sample().is_none());
        assert!(
            !s.wants_prompt(),
            "unarmed, a model's prompt doesn't matter"
        );
        s.arm(at(b, 10), false);
        assert!(s.wants_prompt());
        // A cold pane: its first versions have no prompt yet, so their paints don't count.
        s.model_applied(false, 1);
        s.drawn(1, Some(at(b, 20)));
        s.painted(1, at(b, 22));
        assert!(s.sample().is_none());
        s.model_applied(true, 2);
        assert!(
            !s.wants_prompt(),
            "once the prompt is seen, later models don't matter"
        );
        s.model_applied(true, 3);
        s.drawn(2, Some(at(b, 30)));
        s.painted(2, at(b, 34));
        // Later paints don't move it.
        s.drawn(3, Some(at(b, 40)));
        s.painted(3, at(b, 44));
        let got = s.sample().unwrap();
        assert_eq!(got.to_painted, Duration::from_millis(24));
        assert_eq!(got.to_presented, Some(Duration::from_millis(20)));
    }

    #[test]
    fn switch_probe_stamps_first_painted_immediately_for_warm() {
        let b = Instant::now();
        let mut s = SwitchStamps::default();
        s.arm(at(b, 0), true);
        assert!(s.armed());
        // A held pane is at its prompt already: its first paint is the switch.
        s.drawn(7, Some(at(b, 5)));
        s.painted(7, at(b, 9));
        let got = s.sample().unwrap();
        assert_eq!(got.to_painted, Duration::from_millis(9));
        assert_eq!(got.to_presented, Some(Duration::from_millis(5)));
        // A paint with no stamped draw has no presented time.
        s.arm(at(b, 100), true);
        s.painted(8, at(b, 110));
        assert_eq!(s.sample().unwrap().to_presented, None);
        // Re-arming forgets the last switch.
        s.arm(at(b, 200), false);
        assert!(s.sample().is_none());
    }
}
