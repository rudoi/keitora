//! `SessionsChanged`, `TasksChanged` and `DrivesChanged` from the task DBs: each project's
//! session, task and drive revisions are read on a period, and the rail is told once per
//! tick in which any of them moved (`DrivesChanged` once per project whose drives moved).
//! Every project's DB is polled read-only, so the overview's lanes stay current with no file
//! watcher.
//!
//! Each tick first stamps the registry file and every project's `keitora.toml` (their size
//! and modified time, read with `metadata` only). While the stamp holds, the tick reuses the
//! registry and the configs it last parsed; when it moved, it parses them again and tells
//! `ProjectsChanged`, with `DrivesChanged` for every project, so a project added from the CLI
//! shows without a restart. Each file is stamped before it is parsed, so a write landing
//! mid-parse is parsed on the next tick. A project whose config doesn't resolve is parsed
//! again on every tick until it does. The app's own registry writes restamp the poll
//! ([`Poller::own_write`]): they tell their own events, so only an outside write counts
//! (one that landed since the last tick keeps the baseline, and is told). Every
//! project's pending drive requests are then served, and its pending CLI dispatch requests
//! (on the home). Last, the home's sessions tell the rail dock the server's status and
//! stats ([`crate::sessions::dock`]).
//!
//! A timer thread queues each tick on the backend's worker, so every registry read stays on
//! that one thread. The timer holds the backend's state weakly and ends when the backend is
//! dropped (its stop channel disconnects). Each timed tick then calls its `after_tick` hook
//! (the backend's: queue a check for agents the user quit on the session worker).

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::Duration;

use keitora_core::locks::lock;
use keitora_surfaces::Event;
use keitora_tasks::{ProjectConfig, UserConfig};

use crate::real::{open_task_db, State};

/// What a timed tick calls once it is done.
pub(crate) type AfterTick = Arc<dyn Fn() + Send + Sync>;

/// How often the task DBs are read.
pub(crate) const PERIOD: Duration = Duration::from_millis(2500);

/// A task DB's revisions: its sessions', its tasks' and its drives', and the resolved name
/// of the project it belongs to.
#[derive(Clone, Debug, Default, PartialEq)]
struct DbRevisions {
    name: String,
    sessions: String,
    tasks: String,
    drives: String,
}

/// A file as a tick last saw it: its modified time and length (both, since two writes
/// within one timestamp tick can leave the time equal); `None` when it is missing or can't
/// be read.
type FileStamp = Option<(std::time::SystemTime, u64)>;

/// The registry file and each listed project's `keitora.toml`, as a tick saw them.
#[derive(Clone, Debug, Default, PartialEq)]
struct RegistryStamp {
    registry: FileStamp,
    /// By project root.
    projects: BTreeMap<PathBuf, FileStamp>,
}

/// `path`'s stamp: metadata only, the file is never opened.
fn stamp(path: &Path) -> FileStamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The registry and every project's config (with its registry key), as a tick parsed them.
pub(crate) struct Parsed {
    pub(crate) user: UserConfig,
    pub(crate) configs: Vec<(String, ProjectConfig)>,
}

/// The stamp of the `keitora.toml` of every project `user` lists, one whose config doesn't
/// resolve (or whose file is missing) included: its repair moves the stamp.
fn project_stamps(user: &UserConfig) -> BTreeMap<PathBuf, FileStamp> {
    user.projects
        .values()
        .map(|p| (p.path.clone(), stamp(&p.path.join("keitora.toml"))))
        .collect()
}

/// The stamp of `state`'s registry file and of every `keitora.toml` `user` lists.
fn stamp_of(state: &State, user: &UserConfig) -> RegistryStamp {
    RegistryStamp {
        registry: stamp(state.view.path()),
        projects: project_stamps(user),
    }
}

/// Whether `parsed` resolved every project its registry lists (one that didn't is tried
/// again on every tick until it does).
fn resolved_all(parsed: &Parsed) -> bool {
    parsed.configs.len() == parsed.user.projects.len()
}

/// What moved in a tick.
#[derive(Default)]
struct Moved {
    /// The registry or a project's `keitora.toml` changed since the last tick.
    projects: bool,
    sessions: bool,
    tasks: bool,
    /// The resolved names of the projects whose drives moved (a DB that appeared or went
    /// counts as moved).
    drives: BTreeSet<String>,
    /// Every project's resolved name, read this tick.
    names: Vec<String>,
    /// The registry and configs this tick read; `None` when the registry can't be read.
    parsed: Option<Arc<Parsed>>,
}

/// Each task DB's last revisions, the registry's last stamp and what was parsed under it;
/// each `None` until the first tick sets its baseline.
#[derive(Default)]
struct Revisions {
    dbs: Option<BTreeMap<PathBuf, DbRevisions>>,
    registry: Option<RegistryStamp>,
    /// The last good parse, kept while `registry` holds (never a failed one: a read that
    /// failed is tried again on the next tick).
    parsed: Option<Arc<Parsed>>,
    /// Called right after each parse (tests: a write landing mid-tick).
    #[cfg(test)]
    after_parse: Option<Box<dyn FnMut() + Send>>,
}

impl Revisions {
    /// Stamp the registry and its projects' `keitora.toml`s, then parse them: each file is
    /// stamped before it is read, so a write landing during the parse moves the next
    /// tick's stamp and is parsed then. `None` for a registry that can't be read (only its
    /// file is stamped).
    fn parse_stamped(&mut self, state: &State) -> (RegistryStamp, Option<Arc<Parsed>>) {
        let registry = stamp(state.view.path());
        let Ok(user) = state.load() else {
            let stamp = RegistryStamp {
                registry,
                projects: BTreeMap::new(),
            };
            return (stamp, None);
        };
        let projects = project_stamps(&user);
        let configs = state.configs_by_key(&user);
        #[cfg(test)]
        if let Some(hook) = self.after_parse.as_mut() {
            hook();
        }
        let parsed = Arc::new(Parsed { user, configs });
        (RegistryStamp { registry, projects }, Some(parsed))
    }

    /// Whether the registry and its projects' `keitora.toml`s stand as the last tick
    /// parsed them (false before the first tick, or when it couldn't read the registry).
    fn unmoved(&self, state: &State) -> bool {
        match (&self.registry, &self.parsed) {
            (Some(last), Some(parsed)) => *last == stamp_of(state, &parsed.user),
            _ => false,
        }
    }

    /// Read every project's revisions; which halves moved since the last tick (none on the
    /// first, which only sets the baseline). The stamp is read first: while it matches the
    /// last parse's, and that parse resolved every listed project, it stands and nothing is
    /// parsed again. A registry that can't be read skips the DB halves, and a half that
    /// can't be read keeps its last value: neither tells the rail anything. The registry's
    /// stamp is read every tick, a registry that can't be parsed included (its file alone
    /// is stamped then): a change to it tells `projects`.
    fn tick(&mut self, state: &State) -> Moved {
        let held = self
            .parsed
            .as_ref()
            .filter(|p| resolved_all(p) && self.unmoved(state))
            .cloned();
        let (parsed, projects) = match held {
            Some(parsed) => (Some(parsed), false),
            None => {
                let (next, parsed) = self.parse_stamped(state);
                let projects = self.registry.as_ref().is_some_and(|last| *last != next);
                self.registry = Some(next);
                (parsed, projects)
            }
        };
        self.parsed.clone_from(&parsed);
        let Some(parsed) = parsed else {
            return Moved {
                projects,
                ..Moved::default()
            };
        };
        let mut moved = self.tick_dbs(task_dbs(&parsed.configs));
        moved.projects = projects;
        moved.parsed = Some(parsed);
        moved
    }

    /// Parse the registry again and take its stamp as the baseline, telling nothing: after
    /// the app's own write, which tells its own events. Nothing before the first tick (the
    /// baseline is its), and nothing when the registry can't be read (the next tick reads it).
    fn restamp(&mut self, state: &State) {
        if self.registry.is_none() {
            return;
        }
        let (next, Some(parsed)) = self.parse_stamped(state) else {
            return;
        };
        self.registry = Some(next);
        self.parsed = Some(parsed);
    }

    /// The task DB halves of [`Revisions::tick`], over every project's resolved name and DB.
    fn tick_dbs(&mut self, dbs: Vec<(String, PathBuf)>) -> Moved {
        let names: Vec<String> = dbs.iter().map(|(name, _)| name.clone()).collect();
        let next: BTreeMap<PathBuf, DbRevisions> = dbs
            .into_iter()
            .map(|(name, db)| {
                let last = self
                    .dbs
                    .as_ref()
                    .and_then(|l| l.get(&db))
                    .cloned()
                    .unwrap_or_default();
                let (sessions, tasks, drives) = revisions(&db);
                let rev = DbRevisions {
                    name,
                    sessions: sessions.unwrap_or(last.sessions),
                    tasks: tasks.unwrap_or(last.tasks),
                    drives: drives.unwrap_or(last.drives),
                };
                (db, rev)
            })
            .collect();
        let moved = match &self.dbs {
            None => Moved {
                names,
                ..Moved::default()
            },
            Some(last) => {
                let half = |f: fn(&DbRevisions) -> &String| {
                    next.len() != last.len()
                        || next.iter().any(|(db, r)| last.get(db).map(f) != Some(f(r)))
                };
                let mut drives: BTreeSet<String> = next
                    .iter()
                    .filter(|(db, r)| last.get(*db).map(|l| &l.drives) != Some(&r.drives))
                    .map(|(_, r)| r.name.clone())
                    .collect();
                drives.extend(
                    last.iter()
                        .filter(|(db, _)| !next.contains_key(*db))
                        .map(|(_, r)| r.name.clone()),
                );
                Moved {
                    sessions: half(|r| &r.sessions),
                    tasks: half(|r| &r.tasks),
                    drives,
                    names,
                    ..Moved::default()
                }
            }
        };
        self.dbs = Some(next);
        moved
    }
}

/// Every project's resolved name and task DB, from its config (a project's own
/// `keitora.toml` can move it); a project whose config doesn't resolve has none.
pub(crate) fn task_dbs(configs: &[(String, ProjectConfig)]) -> Vec<(String, PathBuf)> {
    configs
        .iter()
        .map(|(_, pc)| (pc.project.name.clone(), pc.tasks.db_path.clone()))
        .collect()
}

/// `db`'s session, task and drive revisions: `""` (`"0"` for the drives) before anything
/// created it, `None` for one that can't be read.
fn revisions(db: &std::path::Path) -> (Option<String>, Option<String>, Option<String>) {
    match open_task_db(db) {
        Ok(Some(local)) => (
            local.session_revision().ok(),
            local.task_revision().ok(),
            local.drives_revision().ok(),
        ),
        Ok(None) => (Some(String::new()), Some(String::new()), Some("0".into())),
        Err(_) => (None, None, None),
    }
}

/// Each live lane's last agent launch, from `state`'s sessions (none without them).
fn launches_of(
    state: &State,
) -> impl Fn(&keitora_core::session::SessionKey) -> Option<keitora_core::hooks::facts::LaunchRecord> + '_
{
    move |key| state.sessions().and_then(|se| se.last_launch(key))
}

/// The poll's memory, shared by its ticks.
pub(crate) struct Poller {
    revisions: Mutex<Revisions>,
    /// Ticks that panicked. A tick runs off any test's thread, so a panic (a live-path
    /// guard refusal among them) would otherwise go unheard.
    panics: AtomicUsize,
    /// Set by [`Poller::quiet`]: no tick reads anything from then on.
    quiet: AtomicBool,
    /// Set once the first tick has been stamped (perf builds only).
    ticked: AtomicBool,
    /// The status file each tick publishes presence to (held by the backend).
    status: Mutex<Option<Weak<crate::status::StatusLink>>>,
    /// The health monitor each tick gives a turn; `None` without one.
    health: Mutex<Option<crate::health::HealthMonitor>>,
    /// The drive turn tracker each tick steps under the status file's lease (the installed
    /// Keitora's, on real projects); `None` elsewhere.
    turns: Mutex<Option<Arc<crate::flows::turns::TurnEngine>>>,
    /// The monitor's list, for the window (empty without a monitor).
    health_list: Mutex<Option<crate::health::HealthList>>,
}

impl Poller {
    pub(crate) fn new() -> Arc<Poller> {
        Arc::new(Poller {
            revisions: Mutex::new(Revisions::default()),
            panics: AtomicUsize::new(0),
            quiet: AtomicBool::new(false),
            ticked: AtomicBool::new(false),
            status: Mutex::new(None),
            health: Mutex::new(None),
            health_list: Mutex::new(None),
            turns: Mutex::new(None),
        })
    }

    /// One tick over `state`: `ProjectsChanged` when the registry or a project's
    /// `keitora.toml` moved, `SessionsChanged` and `TasksChanged` to the subscribers, each
    /// when its half moved, and `DrivesChanged` once for each project whose drives moved
    /// (every project when the projects moved); then every project's pending drive requests
    /// are served.
    pub(crate) fn run_once(&self, state: &State) {
        if self.quiet.load(Ordering::SeqCst) {
            return;
        }
        // A tick still queued when the backend went reads nothing (its home may be gone).
        if !state.is_live() {
            return;
        }
        let ticked = catch_unwind(AssertUnwindSafe(|| lock(&self.revisions).tick(state)));
        match ticked {
            Ok(moved) => {
                if keitora_probe_counters::ENABLED && !self.ticked.swap(true, Ordering::Relaxed) {
                    keitora_probe_counters::stamps::stamp("first_poll_tick");
                }
                // Every project's drives when the projects moved, else those that moved:
                // each told once.
                let mut drives = moved.drives;
                if moved.projects {
                    state.send(Event::ProjectsChanged);
                    drives.extend(moved.names.iter().cloned());
                }
                if moved.sessions {
                    state.send(Event::SessionsChanged);
                }
                if moved.tasks {
                    state.send(Event::TasksChanged);
                }
                for project in drives {
                    state.send(Event::DrivesChanged { project });
                }
                let names = moved.names;
                // Whether no other Keitora app holds the status.db, read once for both serves
                // (each reads it again before a row it takes).
                let open = state.home().live_requests_open();
                // Every project, every tick: a row left waiting (a send for a busy lane, a
                // woken one) is served once its lane is ready, which moves no revision. A
                // project with nothing pending is only read, never opened writable.
                state.serve_requests_if(names.clone(), open);
                // CLI dispatch requests, here on the worker so none races a board dispatch.
                // Every tick: a filed request moves no revision this poll reads. Served for
                // the home's lanes whose pane runs an agent while no other Keitora app holds
                // the status.db; before the status pass, so the pass counts what is still
                // pending. Each step catches its own panic.
                let served = catch_unwind(AssertUnwindSafe(|| {
                    if let (true, Some(parsed)) = (open, &moved.parsed) {
                        crate::tasks::serve_dispatch_requests(state, parsed, &names);
                    }
                }));
                if served.is_err() {
                    self.panics.fetch_add(1, Ordering::Relaxed);
                    eprintln!("keitora-app: serving the dispatch requests hit a bug");
                }
                // Drive turns, after the serves that recorded this tick's deliveries and
                // before the status pass, under the status file's lease.
                let link = lock(&self.status).as_ref().and_then(Weak::upgrade);
                let engine = lock(&self.turns).clone();
                if let (Some(engine), Some(link)) = (engine, link) {
                    let stepped = catch_unwind(AssertUnwindSafe(|| {
                        engine.pass(
                            state,
                            &*link,
                            std::time::Instant::now(),
                            keitora_tasks::now_ms(),
                        );
                    }));
                    if stepped.is_err() {
                        self.panics.fetch_add(1, Ordering::Relaxed);
                        eprintln!("keitora-app: tracking drive turns hit a bug");
                    }
                }
                // The health monitor's turn (an evaluation when one is due), after the
                // serves it judges and the turn pass whose memory it reads, and before the
                // status pass, so a status file gets this tick's findings with its presence.
                let checked = catch_unwind(AssertUnwindSafe(|| {
                    if let Some(m) = lock(&self.health).as_mut() {
                        let now = std::time::Instant::now();
                        self.with_feeds(state, |feeds| {
                            m.tick(state, now, keitora_tasks::now_ms(), feeds);
                        });
                    }
                }));
                if checked.is_err() {
                    self.panics.fetch_add(1, Ordering::Relaxed);
                    eprintln!("keitora-app: the health checks hit a bug");
                }
                // This tick's pass, as the CLI reads it: every project open, its pending.
                let link = lock(&self.status).as_ref().and_then(Weak::upgrade);
                if let Some(link) = link {
                    // The session views come from the turn engine's pass just above.
                    let engine = lock(&self.turns).clone();
                    let passed = catch_unwind(AssertUnwindSafe(|| {
                        link.pass(state, keitora_tasks::now_ms(), engine.as_deref());
                    }));
                    if passed.is_err() {
                        self.panics.fetch_add(1, Ordering::Relaxed);
                        eprintln!("keitora-app: publishing the status file hit a bug");
                    }
                }
                // The rail dock's read-out of the home's server (and the session count the
                // quit question reads), which no other event keeps current.
                if let Some(se) = state.sessions() {
                    let told = catch_unwind(AssertUnwindSafe(|| se.tell_dock(state)));
                    if told.is_err() {
                        self.panics.fetch_add(1, Ordering::Relaxed);
                        eprintln!("keitora-app: reading the terminal server hit a bug");
                    }
                }
            }
            Err(_) => {
                self.panics.fetch_add(1, Ordering::Relaxed);
                eprintln!("keitora-app: a session poll tick hit a bug");
            }
        }
    }

    /// Run `write`, the app's own registry write (which tells its own events), then take
    /// the registry as it is now as the poll's baseline: the next tick tells
    /// `ProjectsChanged` only for a write made after this. When the registry or a project's
    /// `keitora.toml` had already moved since the last tick (a write from outside the app),
    /// the baseline stays, so the next tick still tells it. On the worker, like the ticks.
    pub(crate) fn own_write<T, E>(
        &self,
        state: &State,
        write: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let reading = || !self.quiet.load(Ordering::SeqCst) && state.is_live();
        let clean = reading()
            && catch_unwind(AssertUnwindSafe(|| lock(&self.revisions).unmoved(state)))
                .unwrap_or_else(|_| {
                    self.panics.fetch_add(1, Ordering::Relaxed);
                    eprintln!("keitora-app: stamping the registry hit a bug");
                    false
                });
        let written = write()?;
        if clean && reading() {
            let restamped = catch_unwind(AssertUnwindSafe(|| lock(&self.revisions).restamp(state)));
            if restamped.is_err() {
                self.panics.fetch_add(1, Ordering::Relaxed);
                eprintln!("keitora-app: restamping the registry hit a bug");
            }
        }
        Ok(written)
    }
    /// Stop reading for good: a tick already queued, or queued after this, does nothing.
    /// For tests, before the home a backend reads is deleted. Whether it already was.
    #[cfg(test)]
    pub(crate) fn quiet(&self) -> bool {
        self.quiet.swap(true, Ordering::SeqCst)
    }

    /// Step `engine` on each tick, under the published status file's lease.
    pub(crate) fn track_turns(&self, engine: Arc<crate::flows::turns::TurnEngine>) {
        *lock(&self.turns) = Some(engine);
    }

    /// Whether a turn tracker is stepped on each tick.
    #[cfg(test)]
    pub(crate) fn tracks_turns(&self) -> bool {
        lock(&self.turns).is_some()
    }

    /// Publish each tick's presence to `link` (while it lives).
    pub(crate) fn publish_status(&self, link: Weak<crate::status::StatusLink>) {
        *lock(&self.status) = Some(link);
    }

    /// Give each tick's turn to `monitor`.
    pub(crate) fn watch_health(&self, monitor: crate::health::HealthMonitor) {
        *lock(&self.health_list) = Some(monitor.list());
        *lock(&self.health) = Some(monitor);
    }

    /// The health monitor's findings (active and recently cleared); none without one.
    pub(crate) fn health_list(&self) -> Vec<keitora_surfaces::HealthFinding> {
        lock(&self.health_list)
            .as_ref()
            .map(|l| lock(l).clone())
            .unwrap_or_default()
    }

    /// Evaluate the health monitor now, outside its period (tests).
    #[cfg(test)]
    pub(crate) fn evaluate_health(&self, state: &State) {
        if let Some(m) = lock(&self.health).as_mut() {
            let now = std::time::Instant::now();
            self.with_feeds(state, |feeds| {
                m.evaluate(state, now, keitora_tasks::now_ms(), feeds);
            });
        }
    }

    /// Run `f` with what this poll feeds the health monitor: the lanes' launches, its turn
    /// tracker, and the link its status file last published.
    fn with_feeds(&self, state: &State, f: impl FnOnce(crate::health::Feeds)) {
        let turns = lock(&self.turns).clone();
        let link = lock(&self.status)
            .as_ref()
            .and_then(Weak::upgrade)
            .and_then(|l| l.link_facts());
        f(crate::health::Feeds {
            launches: &launches_of(state),
            turns: turns.as_deref(),
            link,
        });
    }

    pub(crate) fn panics(&self) -> usize {
        self.panics.load(Ordering::Relaxed)
    }

    /// Queue a tick through `queue` every `period`, until the returned sender is dropped,
    /// the state is gone or `queue` refuses; each tick that read anything ends with
    /// `after_tick`. The caller queues the baseline tick itself, ahead of any read, so no
    /// hook write slips between a first read and the baseline.
    pub(crate) fn spawn(
        self: &Arc<Self>,
        state: Weak<State>,
        queue: impl Fn(Box<dyn FnOnce() + Send>) -> bool + Send + 'static,
        period: Duration,
        after_tick: Option<AfterTick>,
    ) -> (mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        let (stop, stopped) = mpsc::channel::<()>();
        let poller = Arc::clone(self);
        let tick = move || -> bool {
            let Some(state) = state.upgrade() else {
                return false;
            };
            // A held perf lease is renewed here, off the worker, so slow work queued there
            // can't let it lapse; a sampler that stopped anyway starts again on the worker.
            if state.renew_perf() {
                let again = Arc::clone(&state);
                if !queue(Box::new(move || crate::real::start_perf(&again))) {
                    return false;
                }
            }
            let poller = Arc::clone(&poller);
            let after = after_tick.clone();
            queue(Box::new(move || {
                let read = !poller.quiet.load(Ordering::SeqCst) && state.is_live();
                poller.run_once(&state);
                if let (true, Some(after)) = (read, after) {
                    after();
                }
            }))
        };
        let thread = std::thread::Builder::new()
            .name("keitora-session-poll".into())
            .spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(period) {
                    if !tick() {
                        break;
                    }
                }
            })
            .expect("spawning the session poll");
        (stop, thread)
    }
}

#[cfg(test)]
mod tests {
    use keitora_surfaces::contract::World;

    use super::*;

    /// A tick reads the stamp first: while it holds, the registry isn't parsed again, and
    /// the projects it last parsed stand; once it moves, the next tick parses it.
    #[test]
    fn a_tick_parses_the_registry_only_when_its_stamp_moved() {
        let (th, state) = crate::real::tests::test_state(&World::standard());
        let mut revisions = Revisions::default();
        let baseline = revisions.tick(&state);
        assert!(!baseline.projects);
        let reads = state.view.reads();
        let quiet = revisions.tick(&state);
        assert_eq!(
            state.view.reads(),
            reads,
            "an unchanged registry isn't parsed"
        );
        assert!(!quiet.projects);
        assert_eq!(quiet.names, baseline.names);
        assert!(quiet
            .parsed
            .is_some_and(|p| p.configs.len() == baseline.names.len()));
        let mut text = std::fs::read_to_string(th.registry()).unwrap();
        text.push('\n');
        std::fs::write(th.registry(), text).unwrap();
        let moved = revisions.tick(&state);
        assert_eq!(
            state.view.reads(),
            reads + 1,
            "a moved stamp parses it again"
        );
        assert!(moved.projects);
        let again = revisions.tick(&state);
        assert_eq!(state.view.reads(), reads + 1);
        assert!(!again.projects);
    }

    /// A restamp after the app's own write takes the registry as it is now: the next tick
    /// tells nothing and parses nothing.
    #[test]
    fn a_restamp_takes_the_app_s_own_write_as_the_baseline() {
        let (th, state) = crate::real::tests::test_state(&World::standard());
        let mut revisions = Revisions::default();
        revisions.restamp(&state);
        assert!(
            revisions.registry.is_none(),
            "no baseline before the first tick"
        );
        revisions.tick(&state);
        let mut text = std::fs::read_to_string(th.registry()).unwrap();
        text.push('\n');
        std::fs::write(th.registry(), text).unwrap();
        revisions.restamp(&state);
        let reads = state.view.reads();
        assert!(!revisions.tick(&state).projects);
        assert_eq!(state.view.reads(), reads);
    }

    fn other_proj_toml(root: &Path) -> PathBuf {
        root.join("repos").join("other-proj").join("keitora.toml")
    }

    /// A project whose config fails to resolve on one tick is picked up on the tick after
    /// it is repaired, with no registry write between.
    #[test]
    fn a_project_whose_config_failed_is_picked_up_once_repaired() {
        let (th, state) = crate::real::tests::test_state(&World::standard());
        let toml = other_proj_toml(th.root());
        let good = std::fs::read(&toml).unwrap();
        let mut revisions = Revisions::default();
        revisions.tick(&state);
        std::fs::write(&toml, "not toml [").unwrap();
        let broken = revisions.tick(&state);
        assert!(broken.projects);
        assert!(!broken.names.iter().any(|n| n == "other-proj"));
        std::fs::write(&toml, &good).unwrap();
        let repaired = revisions.tick(&state);
        assert!(repaired.projects, "the repair is told");
        assert!(
            repaired.names.iter().any(|n| n == "other-proj"),
            "{:?}",
            repaired.names
        );
    }

    /// A write that lands after a tick parsed a file is parsed on the next tick: the stamp
    /// the tick keeps was read before the parse.
    #[test]
    fn a_write_landing_after_the_parse_is_parsed_on_the_next_tick() {
        let (th, state) = crate::real::tests::test_state(&World::standard());
        let mut revisions = Revisions::default();
        revisions.tick(&state);
        let toml = other_proj_toml(th.root());
        let mut once = true;
        revisions.after_parse = Some(Box::new(move || {
            if std::mem::take(&mut once) {
                let mut text = std::fs::read_to_string(&toml).unwrap();
                text.push_str("# written mid-tick\n");
                std::fs::write(&toml, text).unwrap();
            }
        }));
        let mut text = std::fs::read_to_string(th.registry()).unwrap();
        text.push('\n');
        std::fs::write(th.registry(), text).unwrap();
        assert!(revisions.tick(&state).projects);
        let reads = state.view.reads();
        let next = revisions.tick(&state);
        assert!(next.projects, "the mid-tick write is told");
        assert_eq!(state.view.reads(), reads + 1, "and parsed");
        assert!(!revisions.tick(&state).projects);
    }
}
