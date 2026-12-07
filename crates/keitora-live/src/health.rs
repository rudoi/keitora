//! The app's health monitor: the core's self-diagnostics
//! ([`keitora_core::health`]) over what this backend knows.
//!
//! [`HealthMonitor`] is the findings source. Each poll tick it may evaluate (every
//! [`HealthParts::every`]): it gathers [`HealthInputs`] from the backend's registry, task
//! DBs and the worktrees' hook files, runs the shared checks and reconciler, gates each
//! repair ([`decide`]), runs the repairs it may, keeps the list the window
//! reads ([`HealthMonitor::list`]) and writes the findings to its [`FindingSink`] (the
//! home's status file) while it holds the lease. Nothing here is tied to
//! `health_list`: another publisher (a real-projects status file) takes the same sink and
//! list.
//!
//! What it checks, by home:
//! - Everywhere: the status file's lease, a stalled drive request pipeline, session rows of
//!   unconfigured worktrees, and per worktree its hook files, Codex's project trust,
//!   Antigravity's hook entry, its folder name, and the last live launch's refused start
//!   (live lanes only: a home launch records nothing).
//! - In a build that owns the managed CLI copy (the installed Keitora's identity,
//!   [`crate::managed_cli`]): the `keitora` on PATH.
//! - Where the poll steps a drive turn tracker (the installed Keitora's, on real projects,
//!   while it holds the user's `status.db`): its last pass, as the [`Feeds`] hand it over.
//!   Each hosted lane's view of its agent against the hook row (hooks silent while herdr
//!   sees the agent, herdr's status unknown), each driven lane's recent turns (turns
//!   finishing with no Stop hook, their replies looked up in the agent's transcript, and a
//!   send that showed no activity), and the herdr link the status file publishes
//!   ([`link_input`]). A standby, a home and the app have none of these, so
//!   those checks stay silent there.
//! - Nowhere: the watcher checks. The app polls and has no watcher supervisor, so their
//!   inputs stay empty.
//!
//! Repairs: the hook files of the shown project's worktrees, through the hook writer's own
//! fill (the same files, the same binaries), a drive request pass, and the managed CLI copy
//! when this build owns it; every other repair is refused, and the finding says so.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use keitora_core::health::reconcile::Reconciler;
use keitora_core::health::{
    evaluate, Finding, FindingSink, FindingsOutlet, HealthInputs, KeyHealth, LinkFacts,
    PendingFacts, ProjectInputs, ProjectPipeline, Remedy, TurnHealth, WorktreeInputs,
};
use keitora_core::hooks::cli_install::Refresh;
use keitora_core::hooks::facts::{
    hook_facts_in, FactsPaths, HookFacts, LaunchRecord, SharedFactsFiles,
};
use keitora_core::locks::lock;
use keitora_core::session::SessionKey;
use keitora_core::status::model::read_rows;
use keitora_core::status::pending::{pending_in, DrivePending};
use keitora_core::status::HerdrLink;
use keitora_surfaces::Event;
use keitora_surfaces::HealthFinding;
use keitora_tasks::{CliKind, Config, ProjectConfig, UserConfig};

use crate::flows::turns::TurnEngine;
use crate::hooks::LivePaths;
use crate::managed_cli::{CliParts, CliProbe};
use crate::real::State;

/// The monitor's timing and its live lookups (tests inject them).
pub(crate) struct HealthParts {
    /// Between evaluations.
    pub every: Duration,
    /// How often a worktree's hook facts are re-read from disk.
    pub facts_every: Duration,
    /// How soon after a repair its worktree's facts are re-read.
    pub facts_after_repair: Duration,
    /// The live binaries and global files, for real projects (the hook writer's lookup).
    pub live: crate::sessions::HookLive,
    /// The running app's executable (a translocated or build folder offers no CLI).
    pub exe: Option<PathBuf>,
    /// The managed CLI copy this build owns, if any (the installed Keitora's identity on
    /// Windows).
    pub cli: Option<CliParts>,
}

impl HealthParts {
    /// The desktop monitor's cadence, its live lookups on the machine `host` describes.
    pub(crate) fn production(host: &crate::real::HostEnv) -> HealthParts {
        HealthParts {
            every: Duration::from_secs(30),
            facts_every: Duration::from_secs(5 * 60),
            facts_after_repair: Duration::from_secs(5),
            live: LivePaths::lookup(host),
            exe: std::env::current_exe().ok(),
            cli: CliParts::production(host),
        }
    }
}

#[cfg(test)]
impl HealthParts {
    /// Evaluations only when asked for, facts re-read on every one, no live lookups, no
    /// managed CLI copy.
    pub(crate) fn for_tests() -> HealthParts {
        HealthParts {
            every: Duration::from_secs(3600),
            facts_every: Duration::ZERO,
            facts_after_repair: Duration::ZERO,
            live: std::sync::Arc::new(LivePaths::default),
            exe: None,
            cli: None,
        }
    }
}

/// Each live lane's last agent launch, by session key (the sessions' own records).
pub(crate) type Launches<'a> = &'a dyn Fn(&SessionKey) -> Option<LaunchRecord>;

/// What the poll hands the monitor on each tick, beside the backend's state.
#[derive(Clone, Copy)]
pub(crate) struct Feeds<'a> {
    /// Each live lane's last agent launch.
    pub launches: Launches<'a>,
    /// The poll's turn tracker, stepped earlier in the same tick; `None` where the home has
    /// none (a home, the app).
    pub turns: Option<&'a TurnEngine>,
    /// The herdr link the status file last published (the previous tick's pass), while it
    /// holds the lease.
    pub link: Option<crate::status::LinkFacts>,
}

/// The herdr link as the checks read it: `up` or `down`, as the status file sets it from
/// the turn tracker's reads. Its `unavailable` (a home's file, or the installed
/// Keitora's before the first read) reports no link, so it says nothing.
pub(crate) fn link_input(l: crate::status::LinkFacts) -> Option<LinkFacts> {
    (l.link != HerdrLink::Unavailable).then_some(LinkFacts {
        link: l.link,
        since_ms: l.since_ms,
        last_snapshot_ms: l.last_snapshot_at,
    })
}

/// Why the managed CLI wasn't refreshed: this build doesn't own the `keitora` on PATH.
pub(crate) const NOT_REPAIRED_CLI: &str = "this build doesn't own the keitora on PATH";

/// Whether `remedy` may run, the shown project being `shown` (a resolved name) and
/// `owns_cli` whether this build owns the managed CLI copy; why not when it may not.
pub(crate) fn decide(
    remedy: &Remedy,
    shown: Option<&str>,
    owns_cli: bool,
) -> Result<(), &'static str> {
    match remedy {
        Remedy::ReinstallHooks { project, .. } | Remedy::SyncAgyHooks { project, .. } => {
            match shown == Some(project.as_str()) {
                true => Ok(()),
                false => Err(crate::hooks::FILL_NOT_SHOWN),
            }
        }
        Remedy::RequestPass { .. } => Ok(()),
        Remedy::RefreshCli => match owns_cli {
            true => Ok(()),
            false => Err(NOT_REPAIRED_CLI),
        },
    }
}

/// `found` with every remedy [`decide`] refuses dropped, the finding saying so: its
/// message ends `(not repaired: <why>)` and its detail carries `unrepaired`.
pub(crate) fn gate(found: Vec<Finding>, shown: Option<&str>, owns_cli: bool) -> Vec<Finding> {
    found
        .into_iter()
        .map(|mut f| {
            let refused = f
                .remedy
                .as_ref()
                .and_then(|r| decide(r, shown, owns_cli).err());
            if let Some(why) = refused {
                f.remedy = None;
                f.message = not_repaired(&f.message, why);
                if let Some(d) = f.detail.as_object_mut() {
                    d.insert("unrepaired".into(), why.into());
                }
            }
            f
        })
        .collect()
}

/// A finding's message with why it wasn't repaired.
pub(crate) fn not_repaired(message: &str, why: &str) -> String {
    format!("{message} (not repaired: {why})")
}

/// One worktree's file-backed facts, as last read.
struct CachedFacts {
    provider: CliKind,
    folder: Option<String>,
    facts: Option<HookFacts>,
    due: Instant,
    /// The launch the facts were read after.
    launch_at: Option<i64>,
}

/// The findings the window reads.
pub(crate) type HealthList = Arc<Mutex<Vec<HealthFinding>>>;

/// See the module docs.
pub(crate) struct HealthMonitor {
    parts: HealthParts,
    reconciler: Reconciler,
    outlet: FindingsOutlet,
    files: SharedFactsFiles,
    facts: HashMap<(String, String), CachedFacts>,
    live: Option<(Instant, LivePaths)>,
    /// The `keitora` on PATH, in a build owning the managed copy.
    cli: Option<CliProbe>,
    last: Option<Instant>,
    list: HealthList,
    /// Evaluations run so far.
    pub(crate) evaluations: usize,
}

impl HealthMonitor {
    /// A monitor repairing hook files as the hook writer fills them, and writing to `sink`
    /// while it holds the lease.
    pub(crate) fn new(mut parts: HealthParts, sink: Option<Arc<dyn FindingSink>>) -> HealthMonitor {
        let cli = parts.cli.take().map(CliProbe::new);
        HealthMonitor {
            parts,
            // Each repair is gated before the reconciler sees it.
            reconciler: Reconciler::new(true),
            outlet: FindingsOutlet::new(sink),
            files: SharedFactsFiles::default(),
            facts: HashMap::new(),
            live: None,
            cli,
            last: None,
            list: Arc::default(),
            evaluations: 0,
        }
    }

    /// The list the window reads (active and recently cleared findings).
    pub(crate) fn list(&self) -> HealthList {
        Arc::clone(&self.list)
    }

    /// One poll tick at `now` (wall clock `now_ms`) with the poll's `feeds`: an evaluation
    /// when one is due, else only the lease is followed. Whether it evaluated.
    pub(crate) fn tick(&mut self, state: &State, now: Instant, now_ms: i64, feeds: Feeds) -> bool {
        let due = self
            .last
            .is_none_or(|l| now.saturating_duration_since(l) >= self.parts.every);
        if !due {
            self.outlet.sync(&mut self.reconciler);
            return false;
        }
        self.evaluate(state, now, now_ms, feeds);
        true
    }

    /// Evaluate now: gather, check, reconcile, repair, publish.
    pub(crate) fn evaluate(&mut self, state: &State, now: Instant, now_ms: i64, feeds: Feeds) {
        self.last = Some(now);
        let Ok(user) = state.load() else {
            return;
        };
        let configs = state.configs_by_key(&user);
        let shown = user
            .active
            .as_deref()
            .and_then(|k| configs.iter().find(|(key, _)| key == k))
            .map(|(_, pc)| pc.project.name.clone());
        let inputs = self.gather(state, &user, &configs, (now, now_ms), feeds);
        let found = gate(
            evaluate(&inputs, now_ms),
            shown.as_deref(),
            self.cli.is_some(),
        );
        self.evaluations += 1;
        let out = self.reconciler.reconcile(found, None, now_ms);
        self.outlet.publish(&mut self.reconciler, &out.writes);
        for r in &out.remedies {
            self.repair(state, r, now);
        }
        let all: Vec<HealthFinding> = self
            .reconciler
            .list()
            .iter()
            .filter_map(|f| serde_json::to_value(f).ok())
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect();
        *lock(&self.list) = all.clone();
        // The first evaluation runs on the worker ahead of the window's first read, which
        // takes the list itself; later ones tell it what changed.
        let first = self.evaluations == 1;
        if !first && (out.changed || !out.writes.is_empty()) {
            state.send(Event::HealthChanged(all));
        }
    }

    /// Run one repair the gate let through.
    fn repair(&mut self, state: &State, remedy: &Remedy, now: Instant) {
        match remedy {
            Remedy::ReinstallHooks { project, worktree }
            | Remedy::SyncAgyHooks { project, worktree } => {
                let live = self.live_paths(now);
                let filled = crate::hooks::fill_one(&state.view, &live, project, worktree);
                if let Err(why) = filled {
                    eprintln!("keitora-app: health repair of {project}/{worktree} refused: {why}");
                }
                if let Some(c) = self.facts.get_mut(&(project.clone(), worktree.clone())) {
                    c.due = now + self.parts.facts_after_repair;
                }
            }
            Remedy::RequestPass { project } => state.serve_requests(vec![project.clone()]),
            // Let through only when this build owns the managed copy.
            Remedy::RefreshCli => {
                let Some(cli) = self.cli.as_mut() else {
                    return;
                };
                match cli.refresh() {
                    Refresh::Refreshed => {
                        eprintln!("keitora-app: refreshed the managed keitora CLI on PATH")
                    }
                    Refresh::Failed(why) => {
                        eprintln!("keitora-app: couldn't refresh the managed keitora CLI: {why}")
                    }
                    Refresh::NotManaged | Refresh::Fresh => {}
                }
            }
        }
    }

    /// The live binaries and global files, looked up again every facts period.
    fn live_paths(&mut self, now: Instant) -> LivePaths {
        let fresh = self
            .live
            .as_ref()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) < self.parts.facts_every);
        if !fresh {
            self.live = Some((now, (self.parts.live)()));
        }
        self.live
            .as_ref()
            .map(|(_, l)| l.clone())
            .unwrap_or_default()
    }

    /// Everything the checks read that this backend knows. A worktree's facts are read
    /// again when due or after a new launch; its last launch is set on them every time. With a turn tracker, a hosted lane's view and key facts come
    /// from its last pass, its view stale as the status file publishes it
    /// ([`crate::status::lane_row`]), and a driven lane's turns from its memory; without
    /// one, none. Hook rows and driven worktrees are read from each project's DB, and the
    /// herdr link is the status file's ([`link_input`]).
    fn gather(
        &mut self,
        state: &State,
        user: &UserConfig,
        configs: &[(String, ProjectConfig)],
        (now, now_ms): (Instant, i64),
        feeds: Feeds,
    ) -> HealthInputs {
        let Feeds {
            launches,
            turns,
            link,
        } = feeds;
        let paths = self.facts_paths(state, now_ms);
        let live = self.live_paths(now);
        let published = turns.map(TurnEngine::published);
        let read_fresh = published
            .as_ref()
            .and_then(|p| crate::status::fresh_read(p.last_read.as_ref(), now_ms))
            .is_some();
        let keys: HashMap<SessionKey, KeyHealth> = turns
            .map(|e| e.key_health().into_iter().collect())
            .unwrap_or_default();
        let mut turns: HashMap<SessionKey, TurnHealth> = turns
            .map(|e| e.turn_health().into_iter().collect())
            .unwrap_or_default();
        let mut known = HashSet::new();
        let mut projects = Vec::with_capacity(configs.len());
        for (_, pc) in configs {
            let name = pc.project.name.clone();
            let db = pc.tasks.db_path.clone();
            let evidence = state.stores.with(&db, |rs| read_rows(&rs.store)).ok();
            let pipeline = ProjectPipeline {
                oldest_pending: oldest_pending(state, &db),
                last_pass_ms: state.last_pass(&name),
                restarts: Vec::new(),
            };
            let sources = crate::hooks::bin_sources(&live, pc, user, state.view.roots());
            let mut worktrees = Vec::new();
            let resolved = Config::from_project(pc.clone())
                .resolved_worktrees_with(user)
                .unwrap_or_default();
            for wt in resolved {
                let id = (name.clone(), wt.name.clone());
                known.insert(id.clone());
                let key = SessionKey {
                    project: name.clone(),
                    worktree: wt.name.clone(),
                };
                let launch = launches(&key);
                let launch_at = launch.as_ref().map(|l| l.at_ms);
                let fresh = self.facts.get(&id).is_some_and(|c| {
                    now < c.due && c.provider == wt.cli && c.launch_at == launch_at
                });
                if !fresh {
                    let facts = wt.path.is_dir().then(|| {
                        let last = launch.clone();
                        hook_facts_in(&wt.path, wt.cli, &sources, last, &paths, &self.files)
                    });
                    self.facts.insert(
                        id.clone(),
                        CachedFacts {
                            provider: wt.cli,
                            folder: wt
                                .path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned()),
                            facts,
                            due: now + self.parts.facts_every,
                            launch_at,
                        },
                    );
                }
                let c = &self.facts[&id];
                let mut facts = c.facts.clone();
                if let Some(f) = facts.as_mut() {
                    f.last_launch = launch;
                }
                worktrees.push(WorktreeInputs {
                    name: wt.name.clone(),
                    folder: c.folder.clone(),
                    provider: c.provider,
                    driven: evidence
                        .as_ref()
                        .is_some_and(|ev| ev.drive.driven.contains(&wt.name)),
                    view: published
                        .as_ref()
                        .and_then(|p| crate::status::lane_row(p, &key, read_fresh)),
                    key: keys.get(&key).cloned(),
                    hook: evidence
                        .as_ref()
                        .and_then(|ev| ev.rows.get(&wt.name).cloned()),
                    turns: turns.remove(&key),
                    facts,
                    codex_config: paths
                        .codex_config
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned()),
                });
            }
            projects.push(ProjectInputs {
                name,
                pipeline,
                hook_rows: evidence
                    .map(|ev| {
                        ev.rows
                            .into_iter()
                            .map(|(wt, h)| (wt, h.written_ms))
                            .collect()
                    })
                    .unwrap_or_default(),
                worktrees,
            });
        }
        // Facts of worktrees that left the registry go.
        self.facts.retain(|k, _| known.contains(k));
        let path_cli = self.cli.as_mut().and_then(|c| {
            c.poll(now);
            c.current()
        });
        HealthInputs {
            link: link.and_then(link_input),
            lease: self.outlet.lease(),
            path_cli,
            projects,
        }
    }

    /// Where this home's hook facts are read: its Keitora home's hook log (else the user's
    /// `.keitora`), Antigravity's and Codex's files as those tools resolve them.
    fn facts_paths(&self, state: &State, now_ms: i64) -> FactsPaths {
        let tools = state.home().tools();
        let user_home = tools.user_home();
        let keitora_home = tools
            .keitora_home
            .clone()
            .or_else(|| user_home.as_ref().map(|h| h.join(".keitora")));
        FactsPaths {
            hook_log: keitora_home
                .map(|h| keitora_tasks::hook_log::hook_log_in(&h.join("logs")))
                .unwrap_or_default(),
            agy_hooks_file: user_home
                .as_deref()
                .map(|h| agy_hooks_file(h, state.home().host().antigravity_config.clone())),
            codex_config: tools.codex_home().map(|c| c.join("config.toml")),
            exe: self.parts.exe.clone(),
            now_s: now_ms / 1000,
        }
    }
}

/// Antigravity's hooks file under `home`, moved by `config_dir` (the host's Antigravity
/// config folder).
pub(crate) fn agy_hooks_file(home: &Path, config_dir: Option<PathBuf>) -> PathBuf {
    keitora_core::hooks::antigravity::hooks_file_in(home, config_dir.map(PathBuf::into_os_string))
}

/// A project's oldest pending drive request, as listed.
fn oldest_pending(state: &State, db: &Path) -> Option<PendingFacts> {
    let (drive, _) = pending_in(&state.stores, db);
    let DrivePending::Rows(rows) = drive else {
        return None;
    };
    let r = rows.first()?;
    Some(PendingFacts {
        id: r.id,
        created_at_ms: keitora_tasks::sqlite_utc_to_ms(&r.created_at)?,
        seen: r.seen_at.is_some(),
    })
}

#[cfg(test)]
#[path = "health_tests.rs"]
mod tests;
