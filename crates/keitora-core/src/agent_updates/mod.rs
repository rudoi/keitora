//! Agent CLI updates: knows each CLI's installed and latest version and how it was
//! installed, re-checks on a schedule, and keeps the bookkeeping of an update run (which
//! CLI is running, its watch, the sessions stopped for it and their restart).
//!
//! [`AgentUpdates`] holds the state and every decision over a [`Prober`] and an
//! [`EmitSink`], so it runs in any host and tests without one. The run in the update pane
//! is in [`pane`], over the host's [`UpdatePane`]; the pure rules are in [`model`], the
//! machine-read seam in [`probe`], the version probes in [`version`].

#[cfg(any(test, feature = "test-support"))]
pub mod fakes;
pub mod model;
pub mod pane;
pub mod probe;
pub mod version;

pub use pane::{RunRefusal, UpdatePane, HOST_SHELLS, UPDATE_PANE_SHELLS, UPDATE_PANE_SHELLS_UNIX};

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use keitora_tasks::{CliKind, UserConfig};
use serde::Serialize;

use crate::emit::EmitSink;
use crate::locks::lock;
use crate::session::SessionKey;
use model::{AgentUpdateState, InstallKind, RunOutcome, UpdateCommand};
use probe::Prober;

pub const STATUS_EVENT: &str = "agent-updates://status";
pub const RUN_EVENT: &str = "agent-updates://run";
pub const STOP_EVENT: &str = "agent-updates://stop";
pub const RESTART_EVENT: &str = "agent-updates://restart";
/// Emitted when a launch left a codex pane open on the codex update screen:
/// `{project, worktree, cli}`.
pub const PROMPT_EVENT: &str = "agent-updates://prompt";

/// Grace after launch before the first check starts waiting on recovery, so a boot
/// recovery that has not begun yet is not mistaken for a settled one.
pub const FIRST_CHECK_DELAY: Duration = Duration::from_secs(10);
pub const SETTLE_POLL: Duration = Duration::from_secs(2);
pub const SETTLE_CAP: Duration = Duration::from_secs(3 * 60);
/// How often the schedule re-reads the interval.
pub const SCHEDULE_TICK: Duration = Duration::from_secs(60);
/// A non-forced check this soon after the last one answers with its result instead.
const CHECK_COALESCE: Duration = Duration::from_secs(30);
/// How long a run is watched before it is given up on.
pub const WATCH_MAX: Duration = Duration::from_secs(15 * 60);
/// History lines read per watch poll.
pub const WATCH_LINES: u32 = 50;

/// A session by name, as the frontend keys its panes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct UpdateSession {
    pub project: String,
    pub worktree: String,
}

impl From<&SessionKey> for UpdateSession {
    fn from(k: &SessionKey) -> Self {
        UpdateSession {
            project: k.project.clone(),
            worktree: k.worktree.clone(),
        }
    }
}

/// A session stopped so its CLI could be updated, kept until it is restarted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StoppedSession {
    #[serde(flatten)]
    pub session: UpdateSession,
    pub cli: CliKind,
}

/// One CLI's update picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentUpdateEntry {
    pub cli: CliKind,
    pub state: AgentUpdateState,
    pub installed: Option<String>,
    pub latest: Option<String>,
    /// The executable checked (`None` when not found).
    pub exe: Option<String>,
    pub install_kind: Option<InstallKind>,
    /// What Keitora runs to update, as shown to the user; `None` means there is no
    /// Update button.
    pub command: Option<String>,
    /// The same command, structured, for writing it in the update pane's shell.
    #[serde(skip)]
    pub run: Option<UpdateCommand>,
    /// The command to show the user (the run command, or a suggestion for their own
    /// terminal when there is none).
    pub guidance: Option<String>,
}

impl AgentUpdateEntry {
    pub fn unchecked(cli: CliKind) -> Self {
        AgentUpdateEntry {
            cli,
            state: AgentUpdateState::Unchecked,
            installed: None,
            latest: None,
            exe: None,
            install_kind: None,
            command: None,
            run: None,
            guidance: None,
        }
    }

    fn reassess(&mut self, skipped: Option<&str>) {
        if self.state == AgentUpdateState::Unchecked {
            return;
        }
        self.state = model::assess(
            self.exe.is_some(),
            self.installed.as_deref(),
            self.latest.as_deref(),
            skipped,
            self.command.clone(),
        );
    }
}

/// The `agent_updates_status` reply and the `agent-updates://status` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentUpdatesSnapshot {
    /// One entry per provider, always fully populated.
    pub agents: BTreeMap<CliKind, AgentUpdateEntry>,
    /// RFC 3339 time of the last completed check.
    pub checked_at: Option<String>,
    pub stopped: Vec<StoppedSession>,
    /// The CLI whose update is running in the reserved pane, if any.
    pub running: Option<CliKind>,
}

impl Default for AgentUpdatesSnapshot {
    fn default() -> Self {
        AgentUpdatesSnapshot {
            agents: CliKind::ALL
                .iter()
                .map(|&cli| (cli, AgentUpdateEntry::unchecked(cli)))
                .collect(),
            checked_at: None,
            stopped: Vec::new(),
            running: None,
        }
    }
}

impl AgentUpdatesSnapshot {
    fn entry_mut(&mut self, cli: CliKind) -> &mut AgentUpdateEntry {
        self.agents
            .get_mut(&cli)
            .expect("every provider has an entry")
    }

    fn entry(&self, cli: CliKind) -> &AgentUpdateEntry {
        &self.agents[&cli]
    }
}

/// `agent_update_run` reply: the update running in the reserved pane, as shown to the
/// user ([`UpdateCommand::display`]; never typed), and where it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunPlan {
    pub command: String,
    pub cwd: String,
}

/// A started run, as its watcher needs it.
#[derive(Debug, Clone)]
pub struct RunTicket {
    pub cli: CliKind,
    gen: u64,
    exe: Option<String>,
    before: Option<String>,
    /// What runs, written for the pane's shell once that is known.
    command: UpdateCommand,
    pub plan: RunPlan,
}

impl RunTicket {
    /// What runs, for writing it in the update pane's shell.
    pub fn command(&self) -> &UpdateCommand {
        &self.command
    }
}

/// `agent-updates://run` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunEvent {
    pub cli: CliKind,
    pub outcome: RunOutcome,
}

/// `agent-updates://stop` and `agent-updates://restart` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionsEvent {
    pub cli: CliKind,
    pub keys: Vec<UpdateSession>,
}

/// How a watch ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEnd {
    Done(RunOutcome),
    TimedOut,
    /// A newer run started or the pane was closed.
    Cancelled,
}

/// Managed state: the snapshot plus the seams it is computed through.
pub struct AgentUpdates {
    prober: Box<dyn Prober>,
    sink: Arc<dyn EmitSink>,
    /// The user's home directory: where update runs start.
    home: Option<String>,
    state: Mutex<AgentUpdatesSnapshot>,
    /// Serialises checks so two never probe at once; holds when the last one completed.
    check_lock: Mutex<Option<Instant>>,
    /// Bumped by every run start and close; a watcher whose run is no longer current stops.
    run_gen: Mutex<u64>,
    /// Signalled whenever `run_gen` changes, so a waiting watcher stops at once.
    run_changed: Condvar,
    /// Serialises run starts, so two never open or type into the update pane at once.
    run_lock: Mutex<()>,
}

impl AgentUpdates {
    pub fn new(prober: Box<dyn Prober>, sink: Arc<dyn EmitSink>, home: Option<String>) -> Self {
        AgentUpdates {
            prober,
            sink,
            home,
            state: Mutex::new(AgentUpdatesSnapshot::default()),
            check_lock: Mutex::new(None),
            run_gen: Mutex::new(0),
            run_changed: Condvar::new(),
            run_lock: Mutex::new(()),
        }
    }

    pub fn snapshot(&self) -> AgentUpdatesSnapshot {
        lock(&self.state).clone()
    }

    fn emit<T: Serialize>(&self, event: &str, payload: &T) {
        match serde_json::to_value(payload) {
            Ok(v) => self.sink.emit(event, v),
            Err(e) => log::warn!("[agent-updates] couldn't serialize {event}: {e}"),
        }
    }

    /// Change the snapshot, then emit it.
    fn update(&self, f: impl FnOnce(&mut AgentUpdatesSnapshot)) -> AgentUpdatesSnapshot {
        let snap = {
            let mut state = lock(&self.state);
            f(&mut state);
            state.clone()
        };
        self.emit(STATUS_EVENT, &snap);
        snap
    }

    /// Probe one CLI from scratch.
    fn probe_entry(&self, cli: CliKind, cfg: &UserConfig) -> AgentUpdateEntry {
        let Some(exe) = self.prober.exe(cli, cfg) else {
            return AgentUpdateEntry {
                state: AgentUpdateState::NotInstalled,
                ..AgentUpdateEntry::unchecked(cli)
            };
        };
        let installed = self.prober.installed(cli, &exe);
        let resolved = self.prober.resolve(&exe);
        let kind = model::install_kind(cli, &exe, &resolved, self.home.as_deref());
        // An npm install updates through its own npm when one sits beside it.
        let npm = (kind == InstallKind::Npm)
            .then(|| {
                self.prober
                    .npm_candidates(&exe, &resolved)
                    .into_iter()
                    .find(|p| self.prober.is_file(p))
            })
            .flatten();
        let cmds = model::update_commands(cli, kind, npm.as_deref(), Some(&exe));
        let command = cmds.run.as_ref().map(UpdateCommand::display);
        let latest = self.prober.latest(cli);
        let state = model::assess(
            true,
            installed.as_deref(),
            latest.as_deref(),
            cfg.updates.skipped(cli),
            command.clone(),
        );
        AgentUpdateEntry {
            cli,
            state,
            installed,
            latest,
            exe: Some(exe),
            install_kind: Some(kind),
            command,
            run: cmds.run,
            guidance: Some(cmds.guidance),
        }
    }

    /// Check every provider's CLI (concurrently), store and emit the result. Unless `force`, a check
    /// within [`CHECK_COALESCE`] of the last completed one returns its snapshot unprobed.
    pub fn check(&self, force: bool) -> AgentUpdatesSnapshot {
        let mut last = lock(&self.check_lock);
        if !force && last.is_some_and(|at| at.elapsed() < CHECK_COALESCE) {
            return self.snapshot();
        }
        let cfg = self.prober.config();
        let cfg = &cfg;
        let entries = thread::scope(|s| {
            let handles: Vec<_> = CliKind::ALL
                .iter()
                .map(|&cli| s.spawn(move || self.probe_entry(cli, cfg)))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
                .collect::<Vec<_>>()
        });
        let summary: Vec<String> = entries
            .iter()
            .map(|e| format!("{:?} {:?}", e.cli, e.state))
            .collect();
        log::info!("[agent-updates] checked: {}", summary.join(", "));
        let snap = self.update(|s| {
            for entry in entries {
                s.agents.insert(entry.cli, entry);
            }
            s.checked_at = Some(chrono::Utc::now().to_rfc3339());
        });
        *last = Some(Instant::now());
        snap
    }

    /// Re-assess `cli` after its skipped version changed.
    pub fn skip_changed(&self, cli: CliKind) -> AgentUpdatesSnapshot {
        let cfg = self.prober.config();
        let skipped = cfg.updates.skipped(cli);
        self.update(|s| s.entry_mut(cli).reassess(skipped))
    }

    /// Bump the run generation (superseding any watcher) and wake waiting watchers.
    fn bump_run_gen(&self) -> u64 {
        let gen = {
            let mut gen = lock(&self.run_gen);
            *gen += 1;
            *gen
        };
        self.run_changed.notify_all();
        gen
    }

    /// Start a run of `cli`'s update command. Refused when there is no command to run or
    /// no home directory to run it in. Supersedes any earlier run's watcher.
    pub fn begin_run(&self, cli: CliKind) -> Result<RunTicket, RunRefusal> {
        let entry = self.snapshot().entry(cli).clone();
        let Some(mut command) = entry.run.clone() else {
            return Err(RunRefusal::NoCommand(cli));
        };
        // A host that types only absolute programs names the bare one by its path, found
        // now rather than on every check.
        if let (false, Some(exe)) = (command.program_is_path, entry.exe.as_deref()) {
            let found = self
                .prober
                .absolute_program(cli, &command.program, exe)
                .map_err(RunRefusal::Refused)?;
            if let Some(path) = found {
                command.program = path.replace('\\', "/");
                command.program_is_path = true;
            }
        }
        let cwd = self.home.clone().ok_or(RunRefusal::NoHome)?;
        let gen = self.bump_run_gen();
        self.update(|s| s.running = Some(cli));
        Ok(RunTicket {
            cli,
            gen,
            exe: entry.exe,
            before: entry.installed,
            plan: RunPlan {
                command: command.display(),
                cwd,
            },
            command,
        })
    }

    /// The run generation, bumped by every run start and close.
    #[cfg(any(test, feature = "test-support"))]
    pub fn run_gen(&self) -> u64 {
        *lock(&self.run_gen)
    }

    /// Whether `ticket`'s run is still the current one (not superseded or closed).
    pub fn is_current(&self, ticket: &RunTicket) -> bool {
        *lock(&self.run_gen) == ticket.gen
    }

    /// Wait up to `timeout`, returning early once `ticket`'s run is superseded or closed.
    pub fn wait_unless_superseded(&self, ticket: &RunTicket, timeout: Duration) {
        let gen = lock(&self.run_gen);
        let _ = self
            .run_changed
            .wait_timeout_while(gen, timeout, |g| *g == ticket.gen)
            .unwrap_or_else(PoisonError::into_inner);
    }

    /// Poll `read` (the reserved pane's recent history; `None` while it cannot be read)
    /// until the sentinel shows, the run is superseded, or `max_wait` of waits pass,
    /// calling `wait` with each [`model::watch_delay`] between polls. A completed run is
    /// finished here.
    pub fn watch(
        &self,
        ticket: &RunTicket,
        mut read: impl FnMut() -> Option<String>,
        mut wait: impl FnMut(Duration),
        max_wait: Duration,
    ) -> WatchEnd {
        let mut waited = Duration::ZERO;
        let mut poll = 0;
        while waited < max_wait {
            if !self.is_current(ticket) {
                return WatchEnd::Cancelled;
            }
            if let Some(history) = read() {
                if let Some(code) = model::parse_sentinel(&history) {
                    return WatchEnd::Done(self.finish_run(ticket, code, &history));
                }
            }
            let delay = model::watch_delay(poll);
            wait(delay);
            waited += delay;
            poll += 1;
        }
        if !self.is_current(ticket) {
            return WatchEnd::Cancelled;
        }
        log::warn!(
            "[agent-updates] {:?} update run never reported back",
            ticket.cli
        );
        self.emit(
            RUN_EVENT,
            &RunEvent {
                cli: ticket.cli,
                outcome: RunOutcome::TimedOut,
            },
        );
        self.update(|s| s.running = None);
        WatchEnd::TimedOut
    }

    /// The run exited with `code`: re-probe the version, report the outcome, re-assess.
    fn finish_run(&self, ticket: &RunTicket, code: i32, history: &str) -> RunOutcome {
        let cli = ticket.cli;
        let after = ticket.exe.as_deref().and_then(|exe| {
            self.prober.invalidate(cli, exe);
            self.prober.installed(cli, exe)
        });
        let outcome = model::run_outcome(
            cli,
            code,
            ticket.before.as_deref(),
            after.as_deref(),
            history,
        );
        log::info!("[agent-updates] {cli:?} update run: {outcome:?}");
        self.emit(
            RUN_EVENT,
            &RunEvent {
                cli,
                outcome: outcome.clone(),
            },
        );
        let cfg = self.prober.config();
        let skipped = cfg.updates.skipped(cli);
        self.update(|s| {
            let entry = s.entry_mut(cli);
            if after.is_some() {
                entry.installed = after.clone();
            }
            entry.reassess(skipped);
            s.running = None;
        });
        outcome
    }

    /// Serialise run starts, so two never open or type into the update pane at once: the
    /// host holds this across opening the pane and typing the update.
    pub fn run_serial(&self) -> MutexGuard<'_, ()> {
        lock(&self.run_lock)
    }

    /// The update pane is closing: stop watching it.
    pub fn close(&self) {
        // Waits out a run being started, so a close during it supersedes the run before
        // the caller kills the update pane (which then exists to be killed).
        let _serial = lock(&self.run_lock);
        self.end_run();
    }

    /// End a failed start: log `e`, end the run (the caller holds [`Self::run_serial`]),
    /// hand `e` back.
    pub fn abandon(&self, cli: CliKind, e: String) -> String {
        log::warn!("[agent-updates] {cli:?} update run: {e}");
        self.end_run();
        e
    }

    /// Supersede the current run (its watcher stops) and clear `running`.
    fn end_run(&self) {
        self.bump_run_gen();
        if self.snapshot().running.is_some() {
            self.update(|s| s.running = None);
        }
    }

    /// Record `keys` as stopped for `cli`'s update and tell their panes. Call before
    /// killing them, so a pane knows why it ended when the exit arrives.
    pub fn stop(&self, cli: CliKind, keys: &[SessionKey]) {
        let keys: Vec<UpdateSession> = keys.iter().map(UpdateSession::from).collect();
        self.emit(
            STOP_EVENT,
            &SessionsEvent {
                cli,
                keys: keys.clone(),
            },
        );
        self.update(|s| {
            for session in keys {
                let stopped = StoppedSession { session, cli };
                if !s.stopped.contains(&stopped) {
                    s.stopped.push(stopped);
                }
            }
        });
    }

    /// Ask the frontend to restart `cli`'s sessions: those stopped for its update plus
    /// `live` (its running sessions). Clears the stopped list for `cli`. Returns the keys.
    pub fn restart(&self, cli: CliKind, live: &[SessionKey]) -> Vec<UpdateSession> {
        let mut keys: Vec<UpdateSession> = Vec::new();
        self.update(|s| {
            let (mine, others): (Vec<StoppedSession>, Vec<StoppedSession>) =
                std::mem::take(&mut s.stopped)
                    .into_iter()
                    .partition(|st| st.cli == cli);
            s.stopped = others;
            keys = mine.into_iter().map(|st| st.session).collect();
        });
        for k in live.iter().map(UpdateSession::from) {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        self.emit(
            RESTART_EVENT,
            &SessionsEvent {
                cli,
                keys: keys.clone(),
            },
        );
        keys
    }
}

/// The check schedule: wait [`FIRST_CHECK_DELAY`], then for recovery to settle (at most
/// [`SETTLE_CAP`]), check, then re-check whenever `[updates] agent_check_hours` (re-read
/// every [`SCHEDULE_TICK`]) says one is due. `sleep` waits and answers whether to go on:
/// the host stops the schedule by answering `false`. Returns when stopped.
pub fn run_schedule(
    updates: &AgentUpdates,
    settled: &dyn Fn() -> bool,
    sleep: &dyn Fn(Duration) -> bool,
) {
    if !sleep(FIRST_CHECK_DELAY) {
        return;
    }
    let waiting = Instant::now();
    while !settled() && waiting.elapsed() < SETTLE_CAP {
        if !sleep(SETTLE_POLL) {
            return;
        }
    }
    updates.check(false);
    let mut last = Instant::now();
    while sleep(SCHEDULE_TICK) {
        let hours = updates.prober.config().updates.agent_check_hours();
        if model::check_due(last.elapsed(), hours) {
            updates.check(false);
            last = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fakes::*;
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn starts_unchecked() {
        let (updates, rec) = updates_with(prober(), Arc::default());
        let snap = updates.snapshot();
        assert_eq!(
            snap.agents[&CliKind::Codex].state,
            AgentUpdateState::Unchecked
        );
        assert_eq!(
            snap.agents[&CliKind::Claude].state,
            AgentUpdateState::Unchecked
        );
        assert!(snap.checked_at.is_none());
        assert!(rec.named(STATUS_EVENT).is_empty());
    }

    #[test]
    fn check_assesses_both_clis_and_emits_status() {
        let p = prober();
        let config_calls = p.config_calls.clone();
        let (updates, rec) = updates_with(p, Arc::default());
        let snap = updates.check(true);
        assert_eq!(
            config_calls.load(Ordering::SeqCst),
            1,
            "one config load per check"
        );
        assert_eq!(
            snap.agents[&CliKind::Codex].state,
            AgentUpdateState::Available {
                installed: "0.160.0".into(),
                latest: "0.163.0".into(),
                command: Some("npm install -g @openai/codex@latest".into()),
            }
        );
        assert_eq!(
            snap.agents[&CliKind::Codex].install_kind,
            Some(InstallKind::Npm)
        );
        assert_eq!(
            snap.agents[&CliKind::Claude].state,
            AgentUpdateState::UpToDate
        );
        assert_eq!(
            snap.agents[&CliKind::Claude].install_kind,
            Some(InstallKind::Native)
        );
        assert_eq!(
            snap.agents[&CliKind::Claude].guidance.as_deref(),
            Some("claude update")
        );
        assert!(snap.checked_at.is_some());
        let statuses = rec.named(STATUS_EVENT);
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0]["agents"]["codex"]["state"]["type"], "available");
        assert_eq!(statuses[0]["agents"]["claude"]["cli"], "claude");
    }

    #[test]
    fn a_missing_cli_is_not_installed_and_never_fetched() {
        let mut p = prober();
        p.exes.remove(&CliKind::Claude);
        let calls = p.latest_calls.clone();
        let (updates, _rec) = updates_with(p, Arc::default());
        let snap = updates.check(true);
        assert_eq!(
            snap.agents[&CliKind::Claude].state,
            AgentUpdateState::NotInstalled
        );
        assert_eq!(snap.agents[&CliKind::Claude].exe, None);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "codex only");
    }

    #[test]
    fn unforced_checks_coalesce_until_one_completes_long_enough_ago() {
        let p = prober();
        let calls = p.latest_calls.clone();
        let (updates, rec) = updates_with(p, Arc::default());
        let first = updates.check(false);
        assert_eq!(calls.load(Ordering::SeqCst), 2, "the first check probes");
        assert_eq!(updates.check(false), first, "a recent check answers");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            rec.named(STATUS_EVENT).len(),
            1,
            "a coalesced check emits nothing"
        );
        updates.check(true);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            4,
            "a forced check always probes"
        );
        // Once the last check is older than the window, an unforced one probes again.
        *lock(&updates.check_lock) = Instant::now().checked_sub(CHECK_COALESCE);
        updates.check(false);
        assert_eq!(calls.load(Ordering::SeqCst), 6);
    }

    #[test]
    fn skipping_hides_until_a_newer_release() {
        let skip: Arc<Mutex<Option<String>>> = Arc::default();
        let (updates, _rec) = updates_with(prober(), skip.clone());
        updates.check(true);
        *lock(&skip) = Some("0.163.0".into());
        let snap = updates.skip_changed(CliKind::Codex);
        assert_eq!(
            snap.agents[&CliKind::Codex].state,
            AgentUpdateState::Skipped {
                latest: "0.163.0".into()
            }
        );
        // A later check that finds a newer release shows it again.
        let mut p = prober();
        p.latest.insert(CliKind::Codex, "0.164.0".into());
        let (updates, _rec) = updates_with(p, skip);
        assert!(matches!(
            updates.check(true).agents[&CliKind::Codex].state,
            AgentUpdateState::Available { .. }
        ));
    }

    #[test]
    fn run_is_refused_without_a_command() {
        let mut p = prober();
        p.exes
            .insert(CliKind::Codex, "/Users/me/.codex/bin/codex".into());
        let (updates, rec) = updates_with(p, Arc::default());
        updates.check(true);
        let err = updates.begin_run(CliKind::Codex).unwrap_err().to_string();
        assert!(err.contains("your own terminal"), "{err}");
        assert_eq!(updates.snapshot().running, None);
        assert_eq!(rec.named(STATUS_EVENT).len(), 1, "no running status");
    }

    #[test]
    fn run_plan_carries_the_display_command_and_home() {
        let (updates, _rec) = updates_with(prober(), Arc::default());
        updates.check(true);
        let ticket = updates.begin_run(CliKind::Codex).unwrap();
        assert_eq!(
            ticket.plan,
            RunPlan {
                command: "npm install -g @openai/codex@latest".into(),
                cwd: "/Users/me".into(),
            },
            "what runs, as shown; the typed line depends on the pane's shell"
        );
        assert_eq!(updates.snapshot().running, Some(CliKind::Codex));
    }

    /// The npm beside an npm install runs the update, by its quoted absolute path.
    #[test]
    fn an_npm_install_updates_through_its_own_npm() {
        let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
        let bin = "/Users/me/my node/bin";
        let mut p = prober();
        p.exes.insert(CliKind::Codex, format!("{bin}/codex"));
        p.links.insert(
            format!("{bin}/codex"),
            "/Users/me/my node/lib/node_modules/@openai/codex/bin/codex.js".into(),
        );
        p.files.push(format!("{bin}/{npm}"));
        let (updates, _rec) = updates_with(p, Arc::default());
        let snap = updates.check(true);
        assert_eq!(
            snap.agents[&CliKind::Codex].install_kind,
            Some(InstallKind::Npm)
        );
        assert_eq!(
            snap.agents[&CliKind::Codex].command,
            Some(format!("\"{bin}/{npm}\" install -g @openai/codex@latest")),
            "shown with the path double-quoted"
        );
        assert_eq!(
            snap.agents[&CliKind::Codex].guidance,
            Some(format!("'{bin}/{npm}' install -g @openai/codex@latest"))
        );
        let run = snap.agents[&CliKind::Codex].run.clone().unwrap();
        assert_eq!(run.program, format!("{bin}/{npm}"));
        assert!(run.program_is_path);
    }

    /// A host that types only absolute programs names a bare npm, or Claude's own updater,
    /// by the path it gives when the run starts (a check never asks); a program it gives
    /// none for stays bare, and one it refuses refuses the run with its reason.
    #[test]
    fn a_host_s_absolute_program_replaces_the_bare_name_at_run_time() {
        let codex_npm = |p: &mut FakeProber| {
            p.exes
                .insert(CliKind::Codex, "/opt/homebrew/bin/codex".into());
            p.links.insert(
                "/opt/homebrew/bin/codex".into(),
                "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js".into(),
            );
        };
        let mut p = prober();
        codex_npm(&mut p);
        p.absolute
            .insert("npm".into(), Ok(r"D:\node\npm.cmd".into()));
        p.absolute
            .insert("claude".into(), Ok("/Users/me/.local/bin/claude".into()));
        let (updates, _rec) = updates_with(p, Arc::default());
        let snap = updates.check(true);
        // The check shows the command as Keitora's other hosts do.
        assert_eq!(
            snap.agents[&CliKind::Codex].command.as_deref(),
            Some("npm install -g @openai/codex@latest")
        );
        let codex = updates.begin_run(CliKind::Codex).unwrap();
        assert_eq!(codex.command().program, "D:/node/npm.cmd");
        assert!(codex.command().program_is_path);
        assert_eq!(
            codex.plan.command,
            "D:/node/npm.cmd install -g @openai/codex@latest"
        );
        let claude = updates.begin_run(CliKind::Claude).unwrap();
        assert_eq!(claude.command().program, "/Users/me/.local/bin/claude");
        assert_eq!(claude.command().args, "update");
        assert!(claude.command().program_is_path);
        // Without an answer the bare name stays.
        let mut p = prober();
        codex_npm(&mut p);
        let (updates, _rec) = updates_with(p, Arc::default());
        updates.check(true);
        let run = updates.begin_run(CliKind::Codex).unwrap();
        assert_eq!(run.command().program, "npm");
        assert!(!run.command().program_is_path);
        // A refusal refuses the run, with nothing marked running.
        let mut p = prober();
        codex_npm(&mut p);
        p.absolute
            .insert("npm".into(), Err("another install's npm".into()));
        let (updates, _rec) = updates_with(p, Arc::default());
        updates.check(true);
        match updates.begin_run(CliKind::Codex) {
            Err(RunRefusal::Refused(m)) => assert_eq!(m, "another install's npm"),
            other => panic!("{other:?}"),
        }
        assert_eq!(updates.snapshot().running, None);
    }

    /// A host that names its own npm files is asked in that order, and its npm runs.
    #[test]
    fn a_host_npm_list_finds_the_hosts_own_npm() {
        let bin = "/Users/me/sb/bin/npm";
        let mut p = prober();
        p.exes.insert(CliKind::Codex, format!("{bin}/codex.exe"));
        p.npm_names = Some(vec!["npm.cmd", "npm.exe"]);
        p.files.push(format!("{bin}/npm.exe"));
        let (updates, _rec) = updates_with(p, Arc::default());
        let snap = updates.check(true);
        assert_eq!(
            snap.agents[&CliKind::Codex].install_kind,
            Some(InstallKind::Npm)
        );
        let run = snap.agents[&CliKind::Codex].run.clone().unwrap();
        assert_eq!(run.program, format!("{bin}/npm.exe"));
        assert!(run.program_is_path);
    }

    /// A brew launcher linking into node_modules is an npm install; with no npm found
    /// beside it the update runs the npm on PATH.
    #[test]
    fn a_linked_npm_install_without_its_npm_falls_back_to_path() {
        let mut p = prober();
        p.exes
            .insert(CliKind::Codex, "/opt/homebrew/bin/codex".into());
        p.links.insert(
            "/opt/homebrew/bin/codex".into(),
            "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js".into(),
        );
        let (updates, _rec) = updates_with(p, Arc::default());
        let snap = updates.check(true);
        assert_eq!(
            snap.agents[&CliKind::Codex].install_kind,
            Some(InstallKind::Npm)
        );
        assert_eq!(
            snap.agents[&CliKind::Codex].command.as_deref(),
            Some("npm install -g @openai/codex@latest")
        );
    }

    #[test]
    fn watch_finishes_on_the_sentinel_and_reprobes() {
        let (updates, rec) = updates_with(prober(), Arc::default());
        updates.check(true);
        let ticket = updates.begin_run(CliKind::Codex).unwrap();
        // Not spawned yet, then the typed line, then the exit line.
        let mut reads = vec![
            None,
            Some(format!("$ {}", ticket.plan.command)),
            Some(format!(
                "$ {}\nadded 1 package\n__KEITORA_AGENT_UPDATE_DONE:0\n$ ",
                ticket.plan.command
            )),
        ]
        .into_iter();
        let mut sleeps = 0;
        let end = updates.watch(
            &ticket,
            || reads.next().flatten(),
            |_| sleeps += 1,
            Duration::from_secs(10),
        );
        let outcome = RunOutcome::Updated {
            from: Some("0.160.0".into()),
            to: "0.163.0".into(),
        };
        assert_eq!(end, WatchEnd::Done(outcome.clone()));
        assert_eq!(sleeps, 2);
        assert_eq!(
            rec.named(RUN_EVENT),
            vec![
                serde_json::json!({"cli": "codex", "outcome": {"type": "updated", "from": "0.160.0", "to": "0.163.0"}})
            ]
        );
        let snap = updates.snapshot();
        assert_eq!(
            snap.agents[&CliKind::Codex].state,
            AgentUpdateState::UpToDate
        );
        assert_eq!(
            snap.agents[&CliKind::Codex].installed.as_deref(),
            Some("0.163.0")
        );
        assert_eq!(snap.running, None);
    }

    #[test]
    fn a_failed_run_reports_its_hint_and_keeps_the_banner() {
        let mut p = prober();
        p.after_update.clear();
        let (updates, rec) = updates_with(p, Arc::default());
        updates.check(true);
        let ticket = updates.begin_run(CliKind::Codex).unwrap();
        let history = "npm error code EBUSY\n__KEITORA_AGENT_UPDATE_DONE:1".to_string();
        let end = updates.watch(
            &ticket,
            || Some(history.clone()),
            |_| {},
            Duration::from_secs(5),
        );
        assert_eq!(
            end,
            WatchEnd::Done(RunOutcome::Failed {
                code: 1,
                hint: Some("close running Codex sessions first".into())
            })
        );
        assert_eq!(rec.named(RUN_EVENT).len(), 1);
        assert!(matches!(
            updates.snapshot().agents[&CliKind::Codex].state,
            AgentUpdateState::Available { .. }
        ));
    }

    #[test]
    fn watch_times_out_and_close_cancels() {
        let (updates, rec) = updates_with(prober(), Arc::default());
        updates.check(true);
        let ticket = updates.begin_run(CliKind::Codex).unwrap();
        assert_eq!(
            updates.watch(
                &ticket,
                || Some("still going".into()),
                |_| {},
                Duration::from_secs(3)
            ),
            WatchEnd::TimedOut
        );
        assert_eq!(
            rec.named(RUN_EVENT),
            vec![serde_json::json!({"cli": "codex", "outcome": {"type": "timed_out"}})]
        );
        assert_eq!(updates.snapshot().running, None);

        let ticket = updates.begin_run(CliKind::Codex).unwrap();
        let mut polls = 0;
        let end = updates.watch(
            &ticket,
            || {
                polls += 1;
                if polls == 2 {
                    updates.close();
                }
                None
            },
            |_| {},
            Duration::from_secs(10),
        );
        assert_eq!(end, WatchEnd::Cancelled);
        assert_eq!(polls, 2);
        assert_eq!(updates.snapshot().running, None);
        assert_eq!(
            rec.named(RUN_EVENT).len(),
            1,
            "a cancelled run reports nothing"
        );
    }

    #[test]
    fn a_newer_run_supersedes_the_old_watcher() {
        let (updates, _rec) = updates_with(prober(), Arc::default());
        updates.check(true);
        let old = updates.begin_run(CliKind::Codex).unwrap();
        let _new = updates.begin_run(CliKind::Codex).unwrap();
        assert_eq!(
            updates.watch(
                &old,
                || Some("__KEITORA_AGENT_UPDATE_DONE:0".into()),
                |_| {},
                Duration::from_secs(5)
            ),
            WatchEnd::Cancelled
        );
    }

    #[test]
    fn stop_then_restart_round_trip() {
        let (updates, rec) = updates_with(prober(), Arc::default());
        updates.stop(
            CliKind::Codex,
            &[key("proj", "alpha"), key("proj", "bravo")],
        );
        // Stopping the same key again does not duplicate it.
        updates.stop(CliKind::Codex, &[key("proj", "alpha")]);
        updates.stop(CliKind::Claude, &[key("other-proj", "main")]);
        assert_eq!(updates.snapshot().stopped.len(), 3);
        assert_eq!(
            rec.named(STOP_EVENT)[0],
            serde_json::json!({"cli": "codex", "keys": [
                {"project": "proj", "worktree": "alpha"},
                {"project": "proj", "worktree": "bravo"}
            ]})
        );

        let keys = updates.restart(
            CliKind::Codex,
            &[key("proj", "bravo"), key("proj", "charlie")],
        );
        assert_eq!(
            keys,
            vec![
                UpdateSession::from(&key("proj", "alpha")),
                UpdateSession::from(&key("proj", "bravo")),
                UpdateSession::from(&key("proj", "charlie")),
            ]
        );
        assert_eq!(
            updates.snapshot().stopped,
            vec![StoppedSession {
                session: UpdateSession::from(&key("other-proj", "main")),
                cli: CliKind::Claude
            }],
            "only codex's stopped sessions are cleared"
        );
        assert_eq!(rec.named(RESTART_EVENT).len(), 1);
        assert_eq!(
            rec.named(RESTART_EVENT)[0]["keys"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn watch_waits_back_off_and_stop_at_the_bound() {
        let (updates, rec) = updates_with(prober(), Arc::default());
        updates.check(true);
        let ticket = updates.begin_run(CliKind::Codex).unwrap();
        let mut waits = Vec::new();
        let end = updates.watch(&ticket, || None, |d| waits.push(d), WATCH_MAX);
        assert_eq!(end, WatchEnd::TimedOut);
        let fast = Duration::from_millis(500);
        assert!(waits[..10].iter().all(|d| *d == fast), "{:?}", &waits[..10]);
        assert!(waits[10..].iter().all(|d| *d == Duration::from_secs(2)));
        let total: Duration = waits.iter().sum();
        assert!(
            total >= WATCH_MAX && total < WATCH_MAX + Duration::from_secs(2),
            "bounded at about 15 minutes: {total:?}"
        );
        assert_eq!(rec.named(RUN_EVENT).len(), 1);
    }

    #[test]
    fn close_and_a_newer_run_wake_a_waiting_watcher() {
        let (updates, _rec) = updates_with(prober(), Arc::default());
        updates.check(true);
        let long = Duration::from_secs(30);
        for supersede in [
            (|u: &AgentUpdates| u.close()) as fn(&AgentUpdates),
            |u: &AgentUpdates| {
                u.begin_run(CliKind::Codex).unwrap();
            },
        ] {
            let ticket = updates.begin_run(CliKind::Codex).unwrap();
            let started = Instant::now();
            thread::scope(|s| {
                let waiter = s.spawn(|| updates.wait_unless_superseded(&ticket, long));
                thread::sleep(Duration::from_millis(20));
                supersede(&updates);
                waiter.join().unwrap();
            });
            assert!(started.elapsed() < long / 2, "woken, not timed out");
            assert!(!updates.is_current(&ticket));
        }
    }

    #[test]
    fn a_current_run_waits_out_its_delay() {
        let (updates, _rec) = updates_with(prober(), Arc::default());
        updates.check(true);
        let ticket = updates.begin_run(CliKind::Codex).unwrap();
        let started = Instant::now();
        updates.wait_unless_superseded(&ticket, Duration::from_millis(30));
        assert!(started.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn stopped_session_wire_shape_is_flat() {
        assert_eq!(
            serde_json::to_value(StoppedSession {
                session: UpdateSession::from(&key("proj", "alpha")),
                cli: CliKind::Codex,
            })
            .unwrap(),
            serde_json::json!({"project": "proj", "worktree": "alpha", "cli": "codex"})
        );
    }

    /// [`prober`] plus `agy` at `exe`, installed 1.5.17 with 1.5.18 out.
    fn prober_with_agy(exe: &str) -> FakeProber {
        let mut p = prober();
        p.exes.insert(CliKind::Antigravity, exe.to_string());
        lock(&p.installed).insert(CliKind::Antigravity, "1.5.17".to_string());
        p.latest.insert(CliKind::Antigravity, "1.5.18".to_string());
        p
    }

    fn linux_updates(p: FakeProber) -> AgentUpdates {
        AgentUpdates::new(
            Box::new(p),
            Arc::new(Recorder::default()),
            Some("/home/u".into()),
        )
    }

    #[test]
    fn snapshot_default_has_an_unchecked_entry_per_provider() {
        let snap = AgentUpdatesSnapshot::default();
        assert_eq!(
            snap.agents.keys().copied().collect::<Vec<_>>(),
            vec![CliKind::Claude, CliKind::Codex, CliKind::Antigravity]
        );
        for (cli, entry) in &snap.agents {
            assert_eq!(entry.cli, *cli);
            assert_eq!(entry.state, AgentUpdateState::Unchecked);
        }
    }

    #[test]
    fn check_probes_every_provider() {
        let updates = linux_updates(prober_with_agy("/home/u/.local/bin/agy"));
        let snap = updates.check(true);
        let agy = &snap.agents[&CliKind::Antigravity];
        assert_eq!(
            agy.state,
            AgentUpdateState::Available {
                installed: "1.5.17".into(),
                latest: "1.5.18".into(),
                // By path: the installer's directory may be off the pane's PATH.
                command: Some("/home/u/.local/bin/agy update".into()),
            }
        );
        assert_eq!(agy.install_kind, Some(InstallKind::Native));

        // An install Keitora cannot place offers the official installer instead.
        let updates = linux_updates(prober_with_agy("/srv/tools/agy"));
        let snap = updates.check(true);
        let agy = &snap.agents[&CliKind::Antigravity];
        assert_eq!(
            agy.state,
            AgentUpdateState::Available {
                installed: "1.5.17".into(),
                latest: "1.5.18".into(),
                command: None,
            }
        );
        assert_eq!(agy.run, None);
        assert_eq!(
            agy.guidance.as_deref(),
            model::install_hint(CliKind::Antigravity)
        );
    }

    #[test]
    fn skip_changed_uses_the_antigravity_skip() {
        let p = prober_with_agy("/home/u/.local/bin/agy");
        let skip = p.skip_antigravity.clone();
        let updates = linux_updates(p);
        updates.check(true);
        *lock(&skip) = Some("1.5.18".into());
        let snap = updates.skip_changed(CliKind::Antigravity);
        assert_eq!(
            snap.agents[&CliKind::Antigravity].state,
            AgentUpdateState::Skipped {
                latest: "1.5.18".into()
            }
        );
    }

    #[test]
    fn snapshot_wire_shape_is_keyed_by_provider() {
        let v = serde_json::to_value(AgentUpdatesSnapshot::default()).unwrap();
        let agents = v["agents"].as_object().expect("agents is an object");
        let mut keys: Vec<&str> = agents.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["antigravity", "claude", "codex"]);
        for (key, entry) in agents {
            assert_eq!(entry["cli"], key.as_str());
        }
        assert!(v.get("codex").is_none() && v.get("claude").is_none());
    }

    /// Stopped while it waits, the schedule never checks.
    #[test]
    fn a_schedule_stopped_before_its_first_check_never_checks() {
        let p = prober();
        let latest_calls = p.latest_calls.clone();
        let (updates, _rec) = updates_with(p, Arc::default());
        run_schedule(&updates, &|| true, &|_| false);
        assert_eq!(latest_calls.load(Ordering::SeqCst), 0);
        assert_eq!(updates.snapshot().checked_at, None);
    }

    /// It checks once settled, then only when the interval is due, and stops when asked.
    #[test]
    fn the_schedule_checks_once_then_when_due_until_stopped() {
        let p = prober();
        let latest_calls = p.latest_calls.clone();
        let (updates, _rec) = updates_with(p, Arc::default());
        let sleeps = std::cell::Cell::new(0);
        run_schedule(&updates, &|| true, &|_| {
            sleeps.set(sleeps.get() + 1);
            sleeps.get() < 4
        });
        // The first delay, then three ticks (the default 6 h is never due in a test).
        assert_eq!(sleeps.get(), 4);
        assert!(updates.snapshot().checked_at.is_some());
        assert_eq!(
            latest_calls.load(Ordering::SeqCst),
            2,
            "one check of two CLIs"
        );
    }
}
