//! The contract suite: the same checks run unchanged against every world (the Demo in
//! `keitora-demo`, the live backend over a Test home in `keitora-live`) over the same
//! [`World`], so the two can't drift apart.
//!
//! One module and one macro per Surface: [`sessions_contract!`](crate::sessions_contract),
//! [`tasks_contract!`](crate::tasks_contract), [`projects_contract!`](crate::projects_contract),
//! [`diff_contract!`](crate::diff_contract), [`settings_contract!`](crate::settings_contract),
//! [`agent_updates_contract!`](crate::agent_updates_contract) and
//! [`perf_contract!`](crate::perf_contract) each take one maker, `fn(&World) -> Subject`, and
//! expand one `#[test]` per contract. A cross-Surface case reads two fields of the one
//! handle. The updater's suite, [`updates_contract!`](crate::updates_contract), runs on any
//! [`Updates`](crate::Updates) on its own: an updater is not a world.
//!
//! Surfaces a world only answers at skeleton depth are checked loosely (every read
//! resolves, `Ok` or `Unavailable`). The diff surface is checked in full on the standard
//! world's changed worktree.

use std::any::Any;
use std::time::{Duration, Instant};

use futures::executor::block_on;

use crate::agent_updates::AgentUpdatesSnapshot;
use crate::providers::ByCli;
use crate::settings::{ProjectSettingsSave, UserSettingsSave};
use crate::tasks::{ClaimOutcome, Priority, TaskStatus, TaskUpdatePatch, ALREADY_DISPATCHED};
use crate::transfer::{TransferOutcome, TransferPhase};
pub use crate::world::{World, WorldProject, WorldSession, WorldWorktree};
use crate::{
    AgentPresence, CliKind, DaemonRecovery, DaemonState, DepsRunState, DepsTier, Keitora,
    ProjectSummary, RecoveryItemState, RecoveryPhase, ResumeOutcome, SessionState, WorktreeSession,
    WorktreeStatus, CLI_KINDS,
};
use crate::{BackendError, BackendFuture, Event, EventReceiver};
pub use updates::{drain, drain_told, ImmediateTimer, MakeUpdates, UpdatesSubject};

pub mod agent_updates;
pub mod diff;
pub mod perf;
pub mod projects;
pub mod sessions;
pub mod settings;
pub mod tasks;
pub mod updates;

/// A world under contract: its Surfaces, whatever must live as long as it (a temp dir),
/// and how a test drives the world and the fakes under it. Every world fills every field.
pub struct Subject {
    /// The world's Surfaces and its event stream.
    pub keitora: Keitora,
    pub keep: Box<dyn Any>,
    /// Write a hook row in the world the Surfaces read.
    pub set_hook: SetHook,
    /// Rename a task in the world the Surfaces read.
    pub set_task_title: SetTaskTitle,
    /// Let the world notice what changed under it now, as it would on its own period
    /// (a no-op for a world that is told at once).
    pub tick: Box<dyn Fn()>,
    /// Crash the world's own server now (`starved`: with memory too low to restart until
    /// the user says so). `None` for a world with no server of its own.
    pub crash_server: Option<Box<dyn Fn(bool)>>,
    /// Let recovery move one step (the Demo: its tick; a world whose recovery runs on its
    /// own thread: a short wait).
    pub step_recovery: Box<dyn Fn()>,
    /// The Codex the transfers import from.
    pub codex: FakeCodexScript,
    /// What the world's panes were typed.
    pub panes: FakePanes,
    /// The update run of a CLI exits with this code.
    pub finish_run: Box<dyn Fn(CliKind, i32)>,
    /// Run the world until the condition holds (bounded; a test fails on the outcome).
    pub run_until: Box<dyn Fn(Until)>,
    /// `(registry key, driver, driven, pending prompts)`: bind a drive as a CLI
    /// `keitora drive` would, with the driven agent's hook filing the prompts.
    pub seed_drive: SeedDrive,
    /// What the settings writes saved so far.
    pub saved: Box<dyn Fn() -> Saved>,
    /// A herdr a pin is accepted for (a file the world's probe reads as herdr 0.9.6).
    pub herdr_fixture: Box<dyn Fn() -> String>,
}

/// Builds a subject loaded with a world.
pub type Make<'a> = &'a dyn Fn(&World) -> Subject;

use crate::rules::TRANSFER_IN_PROGRESS;

/// One overview row as the contract compares it: key, resolved name, worktrees.
type OverviewRow = (String, String, Vec<(String, WorktreeStatus)>);

/// One session as the contract compares it: project (resolved name), worktree, state.
type SessionRow = (String, String, SessionState);

fn session_rows<'a>(rows: impl IntoIterator<Item = &'a WorktreeSession>) -> Vec<SessionRow> {
    let mut v: Vec<SessionRow> = rows
        .into_iter()
        .map(|s| (s.project.clone(), s.worktree.clone(), s.state))
        .collect();
    v.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    v
}

/// The world's sessions of the project registered as `key`, as the backend reports them.
fn world_session_rows(world: &World, key: &str) -> Vec<SessionRow> {
    let resolved = &world.project(key).resolved_name;
    let rows: Vec<WorktreeSession> = world
        .sessions_of(key)
        .into_iter()
        .map(|s| WorktreeSession::new(resolved, &s.worktree, s.state))
        .collect();
    session_rows(&rows)
}

/// Writes a worktree's session as its agent's hook would: project key, worktree, state.
pub type SetHook = Box<dyn Fn(&str, &str, SessionState)>;

/// Renames a task from outside the backend (a `keitora task` run in a shell): project key,
/// task id, title.
pub type SetTaskTitle = Box<dyn Fn(&str, i64, &str)>;

fn keys(b: &Keitora) -> Vec<String> {
    block_on(b.projects.list_projects())
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect()
}

fn current_key(b: &Keitora) -> Option<String> {
    block_on(b.projects.current_project())
        .unwrap()
        .map(|p| p.name)
}

/// The position of the first event `want` accepts at or after `from`.
fn find(events: &[Event], from: usize, want: impl Fn(&Event) -> bool) -> Option<usize> {
    events
        .iter()
        .enumerate()
        .skip(from)
        .find(|(_, e)| want(e))
        .map(|(i, _)| i)
}

/// Whether the backend's own herdr server is connected now.
fn connected(b: &Keitora) -> bool {
    block_on(b.sessions.daemon_status()).unwrap().state == DaemonState::Connected
}

/// `worktree`'s row in the active project's sessions.
fn session_row(b: &Keitora, worktree: &str) -> Option<WorktreeSession> {
    block_on(b.sessions.sessions_list())
        .unwrap()
        .into_iter()
        .find(|r| r.worktree == worktree)
}

/// Whether the active project's `worktree` reads terminated.
fn terminated(b: &Keitora, worktree: &str) -> bool {
    block_on(b.projects.worktrees())
        .unwrap()
        .worktrees
        .iter()
        .any(|w| w.name == worktree && w.terminated)
}

fn unavailable<T: std::fmt::Debug>(r: Result<T, BackendError>) -> bool {
    matches!(r, Err(BackendError::Unavailable(_)))
}

/// The project and worktrees the resume and recovery cases launch: two worktrees of the
/// standard world's active project.
const RESUME_PROJECT: &str = "proj-core";

const RESUME_FIRST: &str = "alpha";

const RESUME_SECOND: &str = "proj";

/// The standard world with no session running yet, so a crash queues exactly the sessions
/// a case launched.
fn recovery_world() -> World {
    World {
        sessions: Vec::new(),
        ..World::standard()
    }
}

/// The `ResumeNotice`s among `events`, in order, as `(outcome, fell_back)`.
pub fn notices(events: &[Event]) -> Vec<(ResumeOutcome, bool)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ResumeNotice {
                outcome, fell_back, ..
            } => Some((*outcome, *fell_back)),
            _ => None,
        })
        .collect()
}

/// The worktrees the `ResumeNotice`s among `events` name.
fn noticed_worktrees(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ResumeNotice { worktree, .. } => Some(worktree.clone()),
            _ => None,
        })
        .collect()
}

/// Step recovery until its snapshot satisfies `pred` (up to 400 steps), and return that
/// snapshot; panics with the last one if it never does.
pub fn until_recovery(s: &Subject, pred: impl Fn(&DaemonRecovery) -> bool) -> DaemonRecovery {
    let mut last = None;
    for _ in 0..400 {
        let r = block_on(s.keitora.sessions.daemon_recovery()).unwrap();
        if pred(&r) {
            return r;
        }
        last = Some(r);
        (s.step_recovery)();
    }
    panic!("recovery never got there; last snapshot: {last:?}");
}

fn healthy(r: &DaemonRecovery) -> bool {
    r.phase == RecoveryPhase::Healthy
}

fn waiting_for_memory(r: &DaemonRecovery) -> bool {
    r.phase == RecoveryPhase::AwaitHeadroom && r.can_resume_now
}

/// Waiting for memory with `worktree` of the resume project queued (a backend whose
/// recovery restarts its server before it queues anything may pass through a wait with
/// nothing queued yet).
fn waiting_with(r: &DaemonRecovery, worktree: &str) -> bool {
    r.phase == RecoveryPhase::AwaitHeadroom
        && r.queue
            .iter()
            .any(|q| q.project == RESUME_PROJECT && q.worktree == worktree)
}

/// Whether `want` appears in `seen` in order (other phases allowed between).
fn in_order(seen: &[RecoveryPhase], want: &[RecoveryPhase]) -> bool {
    let mut it = seen.iter();
    want.iter().all(|w| it.any(|s| s == w))
}

/// `key`'s overview row for `worktree`.
fn overview_row(b: &Keitora, key: &str, worktree: &str) -> Option<WorktreeSession> {
    block_on(b.projects.projects_overview())
        .unwrap()
        .into_iter()
        .find(|o| o.key == key)?
        .sessions
        .into_iter()
        .find(|r| r.worktree == worktree)
}

/// A session row's state and its agent's presence.
fn lane(r: &WorktreeSession) -> (SessionState, Option<AgentPresence>) {
    (r.state, r.agent)
}

const STARTING: (SessionState, Option<AgentPresence>) =
    (SessionState::Idle, Some(AgentPresence::Starting));

/// A call a backend may not serve yet: `Ok`, or `Unavailable`.
fn ok_or_unavailable<T>(what: &str, r: Result<T, BackendError>) {
    if let Err(e) = r {
        assert!(matches!(e, BackendError::Unavailable(_)), "{what}: {e:?}");
    }
}

fn tasks_world() -> World {
    World::standard().with_tasks()
}

/// `(id, status, assignee)` of every task on the board, sorted.
fn board_rows(b: &Keitora) -> Vec<(i64, TaskStatus, Option<String>)> {
    let mut v: Vec<_> = block_on(b.tasks.board_snapshot())
        .unwrap()
        .tasks
        .into_iter()
        .map(|t| (t.id, t.status, t.assigned_to.clone()))
        .collect();
    v.sort_by_key(|r| r.0);
    v
}

fn task_of(b: &Keitora, id: i64) -> crate::tasks::TaskWithDeps {
    block_on(b.tasks.task_get(id)).unwrap().unwrap().task
}

fn is_invalid<T: std::fmt::Debug>(r: Result<T, BackendError>) -> bool {
    matches!(r, Err(BackendError::Invalid(_)))
}

fn told_tasks(ev: &[Event]) -> usize {
    ev.iter()
        .filter(|e| matches!(e, Event::TasksChanged))
        .count()
}

/// The worktree with changes in the standard world.
const CHANGED: (&str, &str) = ("proj", "alpha");

fn not_found<T: std::fmt::Debug>(what: &str, r: Result<T, BackendError>) {
    match r {
        Err(BackendError::NotFound(_)) => {}
        other => panic!("{what}: want NotFound, got {other:?}"),
    }
}

/// How far [`Subject::run_until`] runs the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    /// Until a `TransferProgress` of this phase is told.
    Phase(TransferPhase),
    /// Until every transfer and switch in flight has its reply.
    Settled,
    /// This many steps of the backend's own clock.
    Steps(u32),
}

/// The Codex a subject's transfers import from.
pub struct FakeCodexScript {
    /// The thread an import resolves with.
    pub thread_id: String,
    /// An import waits at `Importing` until [`FakeCodexScript::release`] (the real
    /// backend's fake app-server; the mock waits for its clock instead).
    pub hold_at_importing: bool,
    /// Lets a held import go on (a no-op without a hold).
    pub release: Box<dyn Fn()>,
}

/// What the subject's panes were typed.
pub struct FakePanes {
    /// Handoff summaries typed into worktree sessions so far.
    pub handoffs: Box<dyn Fn() -> u32>,
    /// Lines typed into the update pane so far; `None` when the backend has no pane to
    /// type into (the mock).
    pub update_lines: Box<dyn Fn() -> Option<Vec<String>>>,
}

/// `(registry key, driver, driven, pending prompts)`.
pub type SeedDrive = Box<dyn Fn(&str, &str, &str, u32)>;

/// The worktree the transfer cases move, and the drive cases' driver.
const MAIN: &str = "proj";

/// The drive cases' driven worktree.
const DRIVEN: &str = "alpha";

/// Events from `rx`, waiting up to 10 s for one that `want` accepts; every event told until
/// then (that one last).
pub fn wait_for(rx: &mut EventReceiver, want: impl Fn(&Event) -> bool) -> Vec<Event> {
    let until = Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    loop {
        while let Ok(e) = rx.try_recv() {
            let done = want(&e);
            seen.push(e);
            if done {
                return seen;
            }
        }
        assert!(Instant::now() < until, "no such event in {seen:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The active project: `(registry key, resolved name)`.
fn project(b: &Keitora) -> ProjectSummary {
    block_on(b.projects.current_project())
        .unwrap()
        .expect("the world has an active project")
}

fn resolved(b: &Keitora) -> String {
    project(b).resolved_name
}

/// The CLI `worktree` of the active project runs.
fn cli_of(b: &Keitora, worktree: &str) -> CliKind {
    block_on(b.projects.worktrees())
        .unwrap()
        .worktrees
        .into_iter()
        .find(|w| w.name == worktree)
        .unwrap_or_else(|| panic!("no worktree {worktree}"))
        .cli
}

/// Run a transfer or switch to its reply: through a held import, then until it settles.
fn finish(s: &Subject, fut: BackendFuture<TransferOutcome>, imports: bool) -> TransferOutcome {
    if imports && s.codex.hold_at_importing {
        (s.run_until)(Until::Phase(TransferPhase::Importing));
        (s.codex.release)();
    }
    (s.run_until)(Until::Settled);
    block_on(fut).unwrap()
}

/// Claude to Codex on `MAIN`, to its outcome.
fn import(s: &Subject) -> TransferOutcome {
    let b = &s.keitora;
    let fut = b.sessions.transfer(
        &resolved(b),
        MAIN,
        CliKind::Codex,
        crate::transfer::TransferMode::Transfer,
        None,
    );
    finish(s, fut, true)
}

/// `MAIN` imported to Codex, then handed back to Claude, and its session restarted as the
/// pane overlay does after a transfer (before the settle): the handoff is pending.
fn hand_back(s: &Subject) -> TransferOutcome {
    assert!(matches!(import(s), TransferOutcome::Imported { .. }));
    let b = &s.keitora;
    let p = resolved(b);
    block_on(b.sessions.transfer_settled(&p, MAIN)).unwrap();
    let fut = b.sessions.transfer(
        &p,
        MAIN,
        CliKind::Claude,
        crate::transfer::TransferMode::Transfer,
        None,
    );
    let out = finish(s, fut, false);
    block_on(b.sessions.session_restart(&p, MAIN, false)).unwrap();
    out
}

fn phases(events: &[Event]) -> Vec<TransferPhase> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::TransferProgress(p) => Some(p.phase),
            _ => None,
        })
        .collect()
}

/// Whether `want` appears in `seen` in order (not necessarily adjacent).
fn subsequence<T: PartialEq>(seen: &[T], want: &[T]) -> bool {
    let mut it = seen.iter();
    want.iter().all(|w| it.any(|s| s == w))
}

/// `MAIN` drives `DRIVEN` with `pending` prompts waiting; the resolved name.
fn seeded(s: &Subject, pending: u32) -> String {
    let p = project(&s.keitora);
    (s.seed_drive)(&p.name, MAIN, DRIVEN, pending);
    p.resolved_name
}

fn status(b: &Keitora) -> AgentUpdatesSnapshot {
    block_on(b.agent_updates.agent_updates_status()).unwrap()
}

/// What a backend's settings writes left behind, as the user registry would show it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    /// `[updates] agent_check_hours`.
    pub check_hours: Option<u32>,
    /// `[updates] agent_skip_<cli>`.
    pub skipped: ByCli<Option<String>>,
    /// `[pty] herdr_bin`.
    pub herdr_bin: Option<String>,
}

fn invalid<T: std::fmt::Debug>(what: &str, r: Result<T, BackendError>) {
    assert!(matches!(r, Err(BackendError::Invalid(_))), "{what}: {r:?}");
}

/// The project form as the drawer last read it.
fn project_form(b: &Keitora) -> ProjectSettingsSave {
    block_on(b.settings.get_settings())
        .unwrap()
        .project
        .to_save()
}
