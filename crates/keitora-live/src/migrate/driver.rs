//! The move's driver: it does what the machine's actions say, through traits a test fakes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::backup;
use super::client::{MigrationCall, OldCli, StopPermit};
use super::files::Files;
use super::identity::{self, check, Checked, OldSockets, Procs, Verdict};
use super::journal::{
    Journal, JournalFile, Kind, OnDisk, ProcRecord, SavedSession, SessionResult, State,
};
use super::keymap::{self, Keymap};
use super::machine::{Action, Event, Machine, Outcome};
use super::matching::{self, Lane, Plan, Stored};
use super::panes::{self, PaneList};
use crate::server::isolation::EndpointProbe;

/// Whether the old app runs.
pub trait OldApp: Send + Sync {
    /// Another Keitora app runs: by its bundle, or a `keitora-app` of this user.
    fn running(&self) -> bool;
    /// No app holds the data's status file (false when that can't be told).
    fn data_free(&self) -> bool;
}

pub trait Clock: Send + Sync {
    fn now_secs(&self) -> u64;
    fn sleep(&self, d: Duration);
}

/// The new app's side: its server, its worktrees and its files.
pub trait NewSide: Send + Sync {
    /// Its own server runs and answers.
    fn server_ready(&self) -> bool;
    /// Its own server's processes.
    fn server_pids(&self) -> Vec<u32>;
    fn lanes(&self) -> Result<Vec<Lane>, String>;
    /// The conversations the person cleared, by resolved name, worktree and id.
    fn cleared(&self) -> BTreeSet<(String, String, String)>;
    fn sessions_file(&self) -> PathBuf;
    fn copy_resume(&self, to: &Path) -> Result<(), String>;
    /// Each entry `sessions` would change, hashed as it is now, by name.
    fn fingerprints(&self, sessions: &[SavedSession]) -> BTreeMap<String, String>;
    /// Write `sessions` into the app's files; entries changed since `before` are kept.
    fn write(
        &self,
        sessions: &[SavedSession],
        before: &BTreeMap<String, String>,
    ) -> Result<(), String>;
    /// What became of each session that comes back, by `<key>/<worktree>`.
    fn results(&self, sessions: &[SavedSession]) -> BTreeMap<String, SessionResult>;
}

/// What the old server-less move offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartAnswer {
    Restart,
    NotNow,
    Never,
}

/// The person.
pub trait Ask: Send + Sync {
    /// The old app is still open: true to check again.
    fn old_app_open(&self) -> bool;
    /// Some old terminals can't be reopened: true to stop and restart the rest.
    fn unmatched(&self, plan: &Plan) -> bool;
    /// With no old server: restart its `count` sessions?
    fn restart_old(&self, count: usize) -> RestartAnswer;
    /// A process under the old server is still running: true to check again.
    fn process_left(&self, what: &str) -> bool;
    /// The move started working.
    fn working(&self);
}

pub struct Parts {
    /// The new app's data folder.
    pub data: PathBuf,
    /// The old app's herdr folder.
    pub old_herdr: PathBuf,
    pub files: Box<dyn Files>,
    pub old_app: Box<dyn OldApp>,
    pub sockets: Box<dyn OldSockets>,
    pub procs: Box<dyn Procs>,
    pub cli: Box<dyn OldCli>,
    pub clock: Box<dyn Clock>,
    pub new: Box<dyn NewSide>,
    pub ask: Box<dyn Ask>,
    /// Holds the new app's sessions; dropping it releases them.
    pub hold: Option<Box<dyn Send>>,
}

/// How the move ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub outcome: Outcome,
    /// Sessions that came back.
    pub moved: usize,
}

/// Quiet checks for the old app before asking.
const QUIET: Duration = Duration::from_secs(10);
/// How long another app may hold the data before the move gives up.
const DATA_WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(250);
const CONFIRM: Duration = Duration::from_secs(30);
/// Clean checks in a row that make "gone".
const CLEAN: u32 = 4;
/// How long to wait for every session's result.
const RESULTS: Duration = Duration::from_secs(10 * 60);

pub struct Move {
    p: Parts,
    file: JournalFile,
    journal: Journal,
    keymap: Option<Keymap>,
    stored: Stored,
    lanes: Vec<Lane>,
    plan: Plan,
    panes: Option<String>,
    checked: Option<Checked>,
    on_disk: Option<OnDisk>,
    absent: bool,
    /// For tests: end (as a crash would) once this many actions ran.
    crash_after: Option<usize>,
}

impl Move {
    pub fn new(p: Parts) -> Move {
        Move {
            file: JournalFile::in_data(&p.data),
            p,
            journal: Journal::new(State::Waiting),
            keymap: None,
            stored: Stored::default(),
            lanes: Vec::new(),
            plan: Plan::default(),
            panes: None,
            checked: None,
            on_disk: None,
            absent: false,
            crash_after: None,
        }
    }

    #[cfg(all(test, unix))]
    pub(crate) fn crash_after(mut self, n: usize) -> Move {
        self.crash_after = Some(n);
        self
    }

    /// Run the move to its end. `None` only when a test's crash ended it.
    pub fn run(mut self) -> Option<Report> {
        let mut m = Machine::new();
        let started = self.load();
        let mut action = m.on(Event::Started(started));
        let mut done = 0;
        loop {
            if let Action::End(outcome) = action {
                let moved = self
                    .journal
                    .results
                    .values()
                    .filter(|r| **r == SessionResult::Resumed)
                    .count();
                return Some(Report { outcome, moved });
            }
            if self.crash_after.is_some_and(|n| done >= n) {
                // As a crash would: the hold goes with the process.
                std::mem::forget(self.p.hold.take());
                return None;
            }
            done += 1;
            let event = self.perform(&action, &m);
            action = m.on(event);
        }
    }

    fn load(&mut self) -> Result<Option<State>, String> {
        let j = self.file.load(&*self.p.files)?;
        let state = j.as_ref().map(|j| j.state);
        // Before the stop, every start begins again; from it on, what was saved holds.
        if let Some(j) = j.filter(|j| {
            !matches!(
                j.state,
                State::Waiting | State::Found | State::Saved | State::Approved | State::LeftAlone
            )
        }) {
            self.journal = j;
        }
        Ok(state)
    }

    fn perform(&mut self, action: &Action, m: &Machine) -> Event {
        match action {
            Action::CheckOldApp => self.wait_for_old_app(),
            Action::Identify => self.identify(),
            Action::RecheckStopped => self.recheck_stopped(),
            Action::Journal(state) => self.save_journal(*state, m),
            Action::Save => self.save(),
            Action::Ask => self.ask(),
            Action::Reread => self.reread(),
            Action::FinalCheck => self.final_check(),
            Action::Stop => self.stop(),
            Action::Confirm => self.confirm(),
            Action::ConfirmAbsent => self.confirm_absent(),
            Action::Write => match self
                .p
                .new
                .write(&self.journal.sessions, &self.journal.before)
            {
                Ok(()) => Event::Written,
                Err(e) => Event::WriteFailed(e),
            },
            Action::Release => {
                drop(self.p.hold.take());
                Event::Released
            }
            Action::AwaitResults => self.await_results(),
            Action::End(_) => Event::Released,
        }
    }

    fn wait_for_old_app(&mut self) -> Event {
        let a = &*self.p.old_app;
        // How long only the data has been held, across the quiet rounds.
        let mut held = Duration::ZERO;
        loop {
            let mut waited = Duration::ZERO;
            while waited < QUIET {
                match (a.running(), a.data_free()) {
                    (false, true) => return Event::OldAppGone,
                    (false, false) => held += POLL,
                    (true, _) => held = Duration::ZERO,
                }
                if held >= DATA_WAIT {
                    return Event::OldAppRunning("another Keitora may be using this data".into());
                }
                self.p.clock.sleep(POLL);
                waited += POLL;
            }
            // Only the data is held: keep waiting, quietly, up to its own limit.
            if a.running() && !self.p.ask.old_app_open() {
                return Event::OldAppRunning("the old Keitora is still open".into());
            }
        }
    }

    fn old_data(&self) -> bool {
        [keymap::FILE, backup::RESUME]
            .iter()
            .any(|f| self.p.files.read(&self.p.old_herdr.join(f)).is_ok())
    }

    fn check(&self) -> Verdict {
        let instance = self.keymap.as_ref().and_then(|k| k.instance);
        let not = self.p.new.server_pids();
        check(&*self.p.sockets, &*self.p.procs, instance, &not)
    }

    /// The server the journal names, found again just now.
    fn same(&mut self) -> Result<(), String> {
        match self.check() {
            Verdict::Found(c) if Some(c.record()) == self.journal.server.as_ref() => {
                self.checked = Some(c);
                Ok(())
            }
            Verdict::Found(_) => Err("the old terminal server changed".into()),
            Verdict::Absent => Err("the old terminal server went away".into()),
            Verdict::Doubt(why) => Err(why),
        }
    }

    fn identify(&mut self) -> Event {
        self.journal = Journal::new(State::Waiting);
        self.keymap = match self.p.files.read(&self.p.old_herdr.join(keymap::FILE)) {
            Ok(bytes) => keymap::parse(&bytes).ok(),
            Err(_) => None,
        };
        match self.check() {
            Verdict::Found(c) => {
                self.journal.server = Some(c.record().clone());
                self.checked = Some(c);
                Event::Found
            }
            Verdict::Absent => {
                self.absent = true;
                Event::Absent {
                    old_data: self.old_data(),
                }
            }
            Verdict::Doubt(why) => Event::Doubt(why),
        }
    }

    fn recheck_stopped(&mut self) -> Event {
        self.keymap = match self.p.files.read(&self.p.old_herdr.join(keymap::FILE)) {
            Ok(bytes) => keymap::parse(&bytes).ok(),
            Err(_) => None,
        };
        if self.same().is_ok() {
            return Event::SameServer;
        }
        match self.until_gone(false) {
            Ok(()) => Event::StoppedServerGone,
            Err(why) => Event::StoppedNotGone(why),
        }
    }

    fn save_journal(&mut self, state: State, m: &Machine) -> Event {
        self.journal.state = state;
        self.journal.reason = m.leaving().map(str::to_string);
        self.journal.updated_at = self.p.clock.now_secs();
        match self.file.save(&*self.p.files, &self.journal) {
            Ok(on_disk) => {
                self.on_disk = Some(on_disk);
                Event::JournalSaved
            }
            Err(e) => Event::JournalFailed(e),
        }
    }

    /// The old server's panes, read between two identity checks.
    fn read_panes(&mut self) -> Result<(String, PaneList), String> {
        self.same()?;
        let server = self.journal.server.clone().ok_or("no old server")?;
        let text = self.p.cli.call(&server, MigrationCall::PaneList)?;
        self.same()?;
        let list = panes::parse(&text)?;
        Ok((text, list))
    }

    fn plan_now(&self, list: Option<&PaneList>) -> Plan {
        match list {
            Some(list) => matching::plan(list, self.keymap.as_ref(), &self.lanes, &self.stored),
            None => matching::plan_without_server(self.keymap.as_ref(), &self.lanes, &self.stored),
        }
    }

    fn save(&mut self) -> Event {
        match self.try_save() {
            Ok(ask) => Event::Saved { ask },
            Err(e) => Event::SaveFailed(e),
        }
    }

    fn try_save(&mut self) -> Result<bool, String> {
        self.p.ask.working();
        let list = match self.absent {
            true => None,
            false => {
                let (text, list) = self.read_panes()?;
                self.panes = Some(text);
                Some(list)
            }
        };
        self.lanes = self.p.new.lanes()?;
        let scratch = self.p.data.join("migration-scratch");
        self.stored = read_old(&self.p.old_herdr, &scratch)?;
        self.stored.cleared = self.p.new.cleared();
        let plan = self.plan_now(list.as_ref());
        let new = &self.p.new;
        let name = backup::save(
            &*self.p.files,
            &self.p.data,
            self.p.clock.now_secs(),
            &backup::Sources {
                old_herdr: &self.p.old_herdr,
                new_sessions: &new.sessions_file(),
                panes: self.panes.as_deref(),
                copy_new_resume: &|to| new.copy_resume(to),
            },
        )?;
        // Sessions saved by an earlier try whose panes went since are kept.
        let mut sessions = plan.sessions.clone();
        for old in &self.journal.sessions {
            let same = |s: &SavedSession| s.key == old.key && s.worktree == old.worktree;
            if !sessions.iter().any(same) {
                sessions.push(old.clone());
            }
        }
        sessions.sort_by(|a, b| (&a.key, &a.worktree).cmp(&(&b.key, &b.worktree)));
        for (k, v) in self.p.new.fingerprints(&sessions) {
            self.journal.before.entry(k).or_insert(v);
        }
        self.journal.backup = Some(name);
        self.journal.sessions = sessions;
        self.journal.unmatched = plan.unmatched.clone();
        self.journal.unmatched.extend(plan.closing.clone());
        let ask = match self.absent {
            true => plan.restarts() > 0,
            false => plan.needs_asking(),
        };
        self.plan = plan;
        Ok(ask)
    }

    fn ask(&mut self) -> Event {
        let a = &*self.p.ask;
        if self.absent {
            return match a.restart_old(self.plan.restarts()) {
                RestartAnswer::Restart => Event::Agreed,
                RestartAnswer::NotNow => Event::Declined,
                RestartAnswer::Never => Event::NeverAsk,
            };
        }
        match a.unmatched(&self.plan) {
            true => Event::Agreed,
            false => Event::Declined,
        }
    }

    fn reread(&mut self) -> Event {
        match self.read_panes() {
            Ok((_, list)) => match self.plan_now(Some(&list)) == self.plan {
                true => Event::Unchanged,
                false => Event::Changed,
            },
            Err(why) => Event::Doubt(why),
        }
    }

    fn old_app_gone(&self) -> Result<(), String> {
        let a = &*self.p.old_app;
        match !a.running() && a.data_free() {
            true => Ok(()),
            false => Err("the old Keitora is open again".into()),
        }
    }

    fn final_check(&mut self) -> Event {
        match self.try_final_check() {
            Ok(()) => Event::Ready,
            Err(why) => Event::Doubt(why),
        }
    }

    fn try_final_check(&mut self) -> Result<(), String> {
        if !self.p.new.server_ready() {
            return Err("Keitora's own terminal server isn't ready".into());
        }
        self.old_app_gone()?;
        self.same()?;
        let server = self.journal.server.clone().ok_or("no old server")?;
        self.p.cli.call(&server, MigrationCall::Status)?;
        self.same()?;
        let under = self
            .p
            .procs
            .descendants(server.pid)
            .ok_or("the processes under the old terminal server can't be listed")?;
        self.journal.processes = under
            .into_iter()
            .map(|(pid, start_time)| ProcRecord { pid, start_time })
            .collect();
        Ok(())
    }

    fn stop(&mut self) -> Event {
        // Every check once more, right before the stop; any doubt sends nothing, and the
        // confirm then finds the server still there.
        let fresh = self.old_app_gone().and_then(|()| self.same());
        let permit = match (fresh, self.checked.as_ref(), self.on_disk.as_ref()) {
            (Ok(()), Some(c), Some(d)) => StopPermit::new(c, d),
            _ => None,
        };
        if let Some(permit) = permit {
            let server = permit.server().clone();
            // A failed or late answer is no proof either way: the confirm decides.
            let _ = self.p.cli.call(&server, MigrationCall::ServerStop(permit));
        }
        Event::StopReturned
    }

    /// What of the old server is still there, if anything.
    fn left(&self) -> Option<String> {
        let procs = &*self.p.procs;
        if let Some(s) = &self.journal.server {
            if identity::alive(procs, s.pid, s.start_time) {
                return Some(format!(
                    "The old terminal server is still running (PID {}). Keitora did not stop it.",
                    s.pid
                ));
            }
        }
        for p in &self.journal.processes {
            if identity::alive(procs, p.pid, p.start_time) {
                let name = procs.facts(p.pid).map(|f| f.image).unwrap_or_default();
                return Some(format!(
                    "{name} (PID {}) is still running. Keitora did not stop it.",
                    p.pid
                ));
            }
        }
        self.sockets_live()
    }

    fn sockets_live(&self) -> Option<String> {
        let s = &*self.p.sockets;
        let paths = s.paths();
        [&paths.api, &paths.client]
            .into_iter()
            .any(|p| s.probe(p) != EndpointProbe::Absent)
            .then(|| "A terminal server still answers on the old sockets.".into())
    }

    /// Wait until nothing is left, on [`CLEAN`] checks in a row; with `ask`, the person may
    /// choose to wait again for a process left.
    fn until_gone(&self, ask: bool) -> Result<(), String> {
        loop {
            let (mut waited, mut clean) = (Duration::ZERO, 0);
            let mut last = None;
            while waited < CONFIRM {
                last = self.left();
                clean = if last.is_none() { clean + 1 } else { 0 };
                if clean >= CLEAN {
                    return Ok(());
                }
                self.p.clock.sleep(POLL);
                waited += POLL;
            }
            let what = last.unwrap_or_default();
            let server_left = self
                .journal
                .server
                .as_ref()
                .is_some_and(|s| identity::alive(&*self.p.procs, s.pid, s.start_time));
            if !ask || server_left || !self.p.ask.process_left(&what) {
                return Err(what);
            }
        }
    }

    fn confirm(&mut self) -> Event {
        match self.until_gone(true) {
            Ok(()) => Event::Gone,
            Err(why) => Event::NotGone(why),
        }
    }

    fn confirm_absent(&mut self) -> Event {
        for _ in 0..CLEAN {
            if let Some(why) = self.sockets_live() {
                return Event::NotGone(why);
            }
            self.p.clock.sleep(POLL);
        }
        Event::Gone
    }

    fn await_results(&mut self) -> Event {
        let back: Vec<SavedSession> = self
            .journal
            .sessions
            .iter()
            .filter(|s| matches!(s.kind, Kind::Shell | Kind::Agent))
            .cloned()
            .collect();
        let mut waited = Duration::ZERO;
        loop {
            self.journal.results = self.p.new.results(&back);
            let all = self
                .journal
                .results
                .values()
                .all(|r| *r != SessionResult::Waiting);
            if all || waited >= RESULTS {
                return Event::AllResulted;
            }
            self.p.clock.sleep(Duration::from_secs(1));
            waited += Duration::from_secs(1);
        }
    }
}

/// The old app's stored conversations and ended sessions, read from a copy in `scratch`.
pub fn read_old(old_herdr: &Path, scratch: &Path) -> Result<Stored, String> {
    let source = old_herdr.join(backup::RESUME);
    if !source.is_file() {
        return Ok(Stored::default());
    }
    let fail = |e: &dyn std::fmt::Display| format!("the old app's {}: {e}", backup::RESUME);
    let _ = std::fs::remove_dir_all(scratch);
    std::fs::create_dir_all(scratch).map_err(|e| fail(&e))?;
    let copy = scratch.join(backup::RESUME);
    std::fs::copy(&source, &copy).map_err(|e| fail(&e))?;
    let wal = old_herdr.join(backup::RESUME_WAL);
    if wal.is_file() {
        std::fs::copy(&wal, scratch.join(backup::RESUME_WAL)).map_err(|e| fail(&e))?;
    }
    #[allow(clippy::disallowed_methods)] // a scratch copy of the old app's resume DB
    let db = keitora_tasks::LocalStore::open(&copy.to_string_lossy()).map_err(|e| fail(&e))?;
    let rows = db.resume_list().map_err(|e| fail(&e))?;
    let ended = db.terminated_list().map_err(|e| fail(&e))?;
    Ok(Stored {
        rows: rows.into_iter().map(|(p, w, r)| ((p, w), r)).collect(),
        ended: ended.into_iter().collect(),
        cleared: BTreeSet::new(),
    })
}

// Only a Mac runs the move, and its fakes speak Unix paths and programs.
#[cfg(all(test, unix))]
#[path = "driver_tests.rs"]
mod tests;
