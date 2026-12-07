//! Mock scenarios: what the mock backend starts from. The hand-written ones live as JSON
//! under `fixtures/` in the model's view-input shapes; `large` is generated in code.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use keitora_surfaces::providers::ByCli;
use keitora_surfaces::tasks::{LogEntry, Priority, Reservation, Task, TaskStatus, TaskWithDeps};
use keitora_surfaces::SessionState;
use keitora_surfaces::{
    ActiveTask, AgentPresence, BuildProgress, BuildState, CliKind, DaemonInfo, DaemonRecovery,
    DaemonState, DaemonStats, DepsRunState, DepsStatus, DriveView, FloorState, HealthFinding,
    WorkflowState, WorktreeActivity, WorktreeInfo, WorktreeSession, WorktreeStatus,
};
use serde::Deserialize;

use keitora_surfaces::format::format_utc;
use keitora_surfaces::SCALE_WORKTREE_COUNTS;

/// The named scenarios, as the app's `--scenario` flag spells them.
pub const SCENARIOS: [&str; 7] = [
    "normal",
    "large",
    "offline",
    "cold",
    "recovering",
    "scale",
    "scale-2x",
];

/// Worktrees per project in the large scenario: the board project, then eleven of eight.
const LARGE_COUNTS: [usize; 12] = [12, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8];

/// The JSON fixtures, by scenario name.
pub const FIXTURES: [(&str, &str); 4] = [
    ("normal", include_str!("../fixtures/normal.json")),
    ("offline", include_str!("../fixtures/offline.json")),
    ("cold", include_str!("../fixtures/cold.json")),
    ("recovering", include_str!("../fixtures/recovering.json")),
];

/// Which provider CLIs are installed.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Providers {
    pub claude: bool,
    pub codex: bool,
    pub antigravity: bool,
}

impl Default for Providers {
    fn default() -> Self {
        Providers {
            claude: true,
            codex: false,
            antigravity: false,
        }
    }
}

impl From<Providers> for ByCli<bool> {
    fn from(p: Providers) -> Self {
        ByCli {
            claude: p.claude,
            codex: p.codex,
            antigravity: p.antigravity,
        }
    }
}

/// One registered project and everything the backend knows about it.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct ProjectFixture {
    /// The registry key.
    pub key: String,
    /// `[project].name`; defaults to the key.
    #[serde(default)]
    pub resolved_name: Option<String>,
    pub root: String,
    #[serde(default = "default_backend")]
    pub backend: String,
    pub worktrees: Vec<WorktreeInfo>,
    /// Session rows; `project` is stamped to the resolved name on load.
    #[serde(default)]
    pub sessions: Vec<WorktreeSession>,
    #[serde(default)]
    pub active_tasks: Vec<ActiveTask>,
    /// Activity rows; `project` is stamped to the resolved name on load.
    #[serde(default)]
    pub activity: Vec<WorktreeActivity>,
    #[serde(default)]
    pub drives: Vec<DriveView>,
    /// Ticks until a busy session finishes its turn; absent means the default.
    #[serde(default)]
    pub busy_for: BTreeMap<String, u32>,
    /// The project's task store, in the board's shape. When present it is the one source
    /// of truth for `active_tasks` and the sessions' `current_task_id` (see
    /// [`ProjectFixture::sync_tasks`]); when absent, those are read as given and the
    /// board is empty.
    #[serde(default)]
    pub tasks: Option<Vec<TaskWithDeps>>,
    /// Tasks dispatched and still reserved (the board's `sent ✓`).
    #[serde(default)]
    pub reservations: Vec<Reservation>,
    /// Worktrees whose mock diff is the large change set (hundreds of files, long diffs).
    #[serde(default)]
    pub large_diff: Vec<String>,
    /// The task store's dependency edges, `(task, depends_on)`, as the store's `task_deps`
    /// holds them. Each task's `blocked_by` (unfinished dependencies) and `blocks` (every
    /// dependent) are derived from them; a fixture never writes those lists.
    #[serde(default)]
    pub deps: Vec<(i64, i64)>,
    /// Each task's activity, newest first.
    #[serde(default)]
    pub logs: BTreeMap<i64, Vec<LogEntry>>,
    /// The highest task id handed out: new ids never reuse a deleted one.
    #[serde(default)]
    pub last_task_id: i64,
}

fn default_backend() -> String {
    "sqlite".to_string()
}

impl ProjectFixture {
    /// A newly registered project: its folder `root`, one worktree (the main one, `main`,
    /// at the root), nothing running.
    pub fn registered(key: &str, root: &str, main: &str) -> ProjectFixture {
        ProjectFixture {
            key: key.to_string(),
            resolved_name: None,
            root: root.to_string(),
            backend: default_backend(),
            worktrees: vec![keitora_surfaces::WorktreeInfo {
                name: main.to_string(),
                path: root.to_string(),
                status: keitora_surfaces::WorktreeStatus::Available,
                cli: keitora_surfaces::CliKind::Claude,
                terminated: false,
            }],
            sessions: Vec::new(),
            active_tasks: Vec::new(),
            activity: Vec::new(),
            drives: Vec::new(),
            busy_for: BTreeMap::new(),
            tasks: None,
            reservations: Vec::new(),
            large_diff: Vec::new(),
            deps: Vec::new(),
            logs: BTreeMap::new(),
            last_task_id: 0,
        }
    }

    pub fn resolved(&self) -> &str {
        self.resolved_name.as_deref().unwrap_or(&self.key)
    }

    /// Derive the rail's view of the task store: `active_tasks` is each worktree's
    /// lowest-id active task, by worktree name, and a session's `current_task_id` is its
    /// worktree's. Without a store, nothing changes.
    pub fn sync_tasks(&mut self) {
        self.derive_deps();
        let Some(tasks) = &self.tasks else { return };
        let mut first: BTreeMap<String, (i64, String)> = BTreeMap::new();
        for t in tasks.iter().filter(|t| t.status == TaskStatus::Active) {
            let Some(wt) = &t.assigned_to else { continue };
            let slot = first
                .entry(wt.clone())
                .or_insert_with(|| (t.id, t.title.clone()));
            if t.id < slot.0 {
                *slot = (t.id, t.title.clone());
            }
        }
        for s in &mut self.sessions {
            s.current_task_id = first.get(&s.worktree).map(|(id, _)| *id);
        }
        self.active_tasks = first
            .into_iter()
            .map(|(worktree, (id, title))| ActiveTask {
                worktree,
                id,
                title,
            })
            .collect();
    }

    /// Derive every task's `blocked_by` and `blocks` from the edges, as the store does:
    /// `blocked_by` holds the dependencies not yet done, `blocks` every dependent.
    fn derive_deps(&mut self) {
        let Some(tasks) = &mut self.tasks else { return };
        let done: BTreeSet<i64> = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Done)
            .map(|t| t.id)
            .collect();
        let mut blocked_by: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut blocks: HashMap<i64, Vec<i64>> = HashMap::new();
        for &(task, dep) in &self.deps {
            if !done.contains(&dep) {
                blocked_by.entry(task).or_default().push(dep);
            }
            blocks.entry(dep).or_default().push(task);
        }
        for t in tasks.iter_mut() {
            t.blocked_by = blocked_by.remove(&t.id).unwrap_or_default();
            t.blocks = blocks.remove(&t.id).unwrap_or_default();
        }
        let max = tasks.iter().map(|t| t.id).max().unwrap_or(0);
        self.last_task_id = self.last_task_id.max(max);
    }

    /// Check the task store hangs together: unique ids; dependency edges between existing
    /// tasks, never on itself and without a cycle; and reservations only on open tasks
    /// assigned to that worktree.
    pub fn validate_tasks(&self) -> Result<(), String> {
        let Some(tasks) = &self.tasks else {
            return if self.reservations.is_empty() {
                Ok(())
            } else {
                Err("reservations without a task store".into())
            };
        };
        let by_id: HashMap<i64, &TaskWithDeps> = tasks.iter().map(|t| (t.id, t)).collect();
        if by_id.len() != tasks.len() {
            return Err("duplicate task ids".into());
        }
        let edges = &self.deps;
        for (task, dep) in edges {
            for id in [task, dep] {
                if !by_id.contains_key(id) {
                    return Err(format!("dependency #{task} -> #{dep} names missing #{id}"));
                }
            }
            if task == dep {
                return Err(format!("#{task} depends on itself"));
            }
        }
        // A cycle: some task reaches itself through its dependencies.
        for &(start, _) in edges {
            let mut seen = BTreeSet::new();
            let mut todo = vec![start];
            while let Some(id) = todo.pop() {
                for &(_, dep) in edges.iter().filter(|(t, _)| *t == id) {
                    if dep == start {
                        return Err(format!("#{start} depends on itself through a cycle"));
                    }
                    if seen.insert(dep) {
                        todo.push(dep);
                    }
                }
            }
        }
        let mut seen = BTreeSet::new();
        for r in &self.reservations {
            let t = by_id
                .get(&r.task_id)
                .ok_or(format!("reservation of missing #{}", r.task_id))?;
            if t.status != TaskStatus::Open || t.assigned_to.as_deref() != Some(&r.worktree) {
                return Err(format!(
                    "reservation #{} on @{} isn't an open task assigned there",
                    r.task_id, r.worktree
                ));
            }
            if !seen.insert(r.task_id) {
                return Err(format!("#{} reserved twice", r.task_id));
            }
        }
        Ok(())
    }
}

/// A whole mock world at its first instant.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Scenario {
    /// The mock clock's start, epoch ms.
    pub now_ms: i64,
    #[serde(default)]
    pub home_dir: Option<String>,
    /// The active project's registry key.
    #[serde(default)]
    pub active: Option<String>,
    /// Ticks a project switch (and the first load) takes before the active project's
    /// worktrees and sessions are ready.
    #[serde(default)]
    pub cold_ticks: u32,
    #[serde(default)]
    pub providers: Providers,
    pub daemon: DaemonInfo,
    pub stats: DaemonStats,
    #[serde(default)]
    pub recovery: DaemonRecovery,
    pub deps: DepsStatus,
    /// Every registered project, in display order.
    pub projects: Vec<ProjectFixture>,
    #[serde(default)]
    pub health: Vec<HealthFinding>,
}

impl Scenario {
    /// Parse a fixture, stamp each session and activity row with its project's resolved
    /// name, and derive the rail's active tasks from any task store.
    pub fn from_json(json: &str) -> Result<Scenario, serde_json::Error> {
        let mut s: Scenario = serde_json::from_str(json)?;
        for p in &mut s.projects {
            let resolved = p.resolved().to_string();
            for row in &mut p.sessions {
                row.project.clone_from(&resolved);
            }
            for row in &mut p.activity {
                row.project.clone_from(&resolved);
            }
            p.sync_tasks();
        }
        Ok(s)
    }

    /// A named scenario; `None` for an unknown name.
    pub fn named(name: &str) -> Option<Scenario> {
        match name {
            "large" => return Some(Scenario::large()),
            "scale" => return Some(Scenario::scale()),
            "scale-2x" => return Some(Scenario::scale_2x()),
            _ => {}
        }
        let (_, json) = FIXTURES.iter().find(|(n, _)| *n == name)?;
        // The fixtures are compiled in and covered by tests, so a parse error is a bug.
        Some(Scenario::from_json(json).expect("bundled fixture parses"))
    }

    /// 12 projects with a deterministic mix of states, for perf work. The active one,
    /// `proj-01`, has 12 worktrees and a 200-task board; the rest have 8 worktrees each
    /// and no task store.
    pub fn large() -> Scenario {
        generated(&LARGE_COUNTS, true)
    }

    /// 11 projects and 62 worktrees (`SCALE_WORKTREE_COUNTS`), no task store and no large
    /// diff; the active project is `proj-01`.
    pub fn scale() -> Scenario {
        generated(&SCALE_WORKTREE_COUNTS, false)
    }

    /// The scale scenario with every project's worktree count doubled.
    pub fn scale_2x() -> Scenario {
        let counts = SCALE_WORKTREE_COUNTS.map(|c| c * 2);
        generated(&counts, false)
    }
}

/// A scenario of `counts.len()` projects with a deterministic mix of states, project `p`
/// holding `counts[p]` worktrees. With `board`, the first project also gets the large
/// board, task store and diff.
fn generated(counts: &[usize], board: bool) -> Scenario {
    const NOW: i64 = 1_792_152_000_000;
    const NAMED: [&str; 4] = ["main", "alpha", "bravo", "charlie"];
    // A running index over every project's worktrees, so pids, branches and task ids
    // never repeat across projects (the board project has more than 8).
    let mut first = 0;
    let projects = (0..counts.len())
        .map(|p| {
            let count = counts[p];
            let base = first;
            first += count;
            let names: Vec<String> = (0..count)
                .map(|w| match NAMED.get(w) {
                    Some(n) => n.to_string(),
                    None => format!("wt-{w}"),
                })
                .collect();
            let key = format!("proj-{:02}", p + 1);
            let root = format!("D:/repos/{key}");
            let mut fx = ProjectFixture {
                key: key.clone(),
                resolved_name: None,
                root: root.clone(),
                backend: default_backend(),
                worktrees: Vec::new(),
                sessions: Vec::new(),
                active_tasks: Vec::new(),
                activity: Vec::new(),
                drives: Vec::new(),
                busy_for: BTreeMap::new(),
                tasks: None,
                reservations: Vec::new(),
                large_diff: if board && p == 0 {
                    vec!["main".to_string()]
                } else {
                    Vec::new()
                },
                deps: Vec::new(),
                logs: BTreeMap::new(),
                last_task_id: 0,
            };
            for (w, name) in names.iter().enumerate() {
                let i = base + w;
                let path = if w == 0 {
                    root.clone()
                } else {
                    format!("{root}-wt/{name}")
                };
                let status = if i % 23 == 22 {
                    WorktreeStatus::Missing
                } else {
                    WorktreeStatus::Available
                };
                let terminated = status == WorktreeStatus::Available && i % 17 == 16;
                fx.worktrees.push(WorktreeInfo {
                    name: name.to_string(),
                    path,
                    status,
                    cli: [CliKind::Claude, CliKind::Codex, CliKind::Antigravity][i % 3],
                    terminated,
                });
                if status != WorktreeStatus::Available {
                    continue;
                }
                let state = match (terminated, i % 5) {
                    (true, _) => SessionState::Offline,
                    (_, 0 | 3) => SessionState::Busy,
                    (_, 1) => SessionState::Waiting,
                    _ => SessionState::Idle,
                };
                let mut s = WorktreeSession::new(&key, name, state);
                s.last_heartbeat = format_utc(NOW - (i as i64 % 40) * 45_000);
                if state != SessionState::Offline {
                    s.pid = Some(10_000 + i as i64);
                    s.agent = Some(AgentPresence::Present);
                }
                if i.is_multiple_of(4) {
                    let id = 100 + i as i64;
                    s.current_task_id = Some(id);
                    fx.active_tasks.push(ActiveTask {
                        worktree: name.to_string(),
                        id,
                        title: format!("Task {id} for {name}"),
                    });
                }
                fx.sessions.push(s);
                let mut a = WorktreeActivity::new(&key, name);
                a.cli = fx.worktrees[w].cli.as_str().to_string();
                a.branch = Some(format!("feature/{name}-{i}"));
                a.working = state == SessionState::Busy;
                if i.is_multiple_of(6) {
                    a.workflow = Some(workflow("implement", 3, 9, Some((i as u32 % 4, 6))));
                }
                if i % 9 == 4 {
                    a.build = Some(running_build(i as u32 % 50, 200, NOW - 30_000));
                }
                fx.activity.push(a);
            }
            if board && p == 0 {
                let (tasks, reservations, deps) = large_board(&fx.sessions, NOW);
                fx.tasks = Some(tasks);
                fx.reservations = reservations;
                fx.deps = deps;
                fx.sync_tasks();
            }
            fx
        })
        .collect();
    Scenario {
        now_ms: NOW,
        home_dir: Some("C:/Users/x".to_string()),
        active: Some("proj-01".to_string()),
        cold_ticks: 0,
        providers: Providers {
            claude: true,
            codex: true,
            antigravity: true,
        },
        daemon: DaemonInfo {
            state: DaemonState::Connected,
            pid: Some(4_242),
            started_at: Some((NOW / 1_000) as u64 - 3_600),
            session_count: 0,
            log_path: Some("C:/Users/x/AppData/Local/keitora/herdr.log".to_string()),
            daemon_version: Some(22),
            reason: None,
            restartable: false,
            restart_advised: false,
        },
        stats: DaemonStats {
            running: true,
            pid: Some(4_242),
            uptime_secs: Some(3_600),
            cpu_percent: Some(4.0),
            mem_bytes: Some(512 * 1024 * 1024),
            version: Some("0.9.5".to_string()),
        },
        recovery: DaemonRecovery::healthy(),
        deps: DepsStatus {
            herdr_installed: true,
            floor: FloorState::Ok,
            platform: Some("windows-x86_64".to_string()),
            run: DepsRunState::Idle,
            ..Default::default()
        },
        projects,
        health: Vec::new(),
    }
}

/// What a named scenario holds, for suites that check group and lane counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    /// Registered projects (rail groups).
    pub projects: usize,
    /// Worktrees across every project (lanes, with every group expanded).
    pub worktrees: usize,
}

/// The shape of the named scenario; `None` for an unknown name.
pub fn shape(name: &str) -> Option<Shape> {
    let s = Scenario::named(name)?;
    Some(Shape {
        projects: s.projects.len(),
        worktrees: s.projects.iter().map(|p| p.worktrees.len()).sum(),
    })
}

/// How many worktrees the large scenario's board project has.
pub const LARGE_BOARD_WORKTREES: usize = 12;
/// How many tasks the large scenario's board holds.
pub const LARGE_BOARD_TASKS: i64 = 200;

/// The large scenario's board over `sessions` (one per worktree, in order): every
/// status, priority and tag count, cards on every worktree, active tasks, reservations
/// on idle worktrees and blocked cards in Open. Deterministic.
/// The large board: tasks, reservations and dependency edges.
type LargeBoard = (Vec<TaskWithDeps>, Vec<Reservation>, Vec<(i64, i64)>);

fn large_board(sessions: &[WorktreeSession], now: i64) -> LargeBoard {
    const TAGS: [&str; 8] = ["ui", "infra", "bug", "perf", "docs", "build", "net", "save"];
    const PRIORITIES: [Priority; 4] = [
        Priority::Low,
        Priority::Normal,
        Priority::High,
        Priority::Urgent,
    ];
    const NOUNS: [&str; 6] = [
        "asset cooker",
        "save format",
        "input map",
        "shader cache",
        "build logs",
        "api client",
    ];
    let wts: Vec<&str> = sessions.iter().map(|s| s.worktree.as_str()).collect();
    let mut tasks: Vec<TaskWithDeps> = (1..=LARGE_BOARD_TASKS)
        .map(|k| {
            let ku = k as usize;
            let status = if k % 20 == 0 {
                TaskStatus::Done
            } else if k % 37 == 0 {
                TaskStatus::Cancelled
            } else if k % 29 == 0 {
                TaskStatus::Backlog
            } else {
                TaskStatus::Open
            };
            let mut t = Task::new(
                k,
                &format!("Rework the {} ({k})", NOUNS[ku % NOUNS.len()]),
                status,
            );
            t.priority = PRIORITIES[(ku * 5 % 7) % 4];
            // 0..=4 distinct tags: the stride 3 is coprime with 8.
            t.tags = (0..(ku * 7) % 5)
                .map(|j| TAGS[(ku + j * 3) % TAGS.len()].to_string())
                .collect();
            if k % 3 != 0 || status.is_terminal() {
                t.assigned_to = Some(wts[(ku / 3) % wts.len()].to_string());
            }
            t.created_at = format_utc(now - k * 60_000);
            t.updated_at.clone_from(&t.created_at);
            TaskWithDeps::new(t)
        })
        .collect();
    // Every fourth live worktree is working on its first card.
    for (w, s) in sessions.iter().enumerate() {
        if w % 4 != 0 || s.state == SessionState::Offline {
            continue;
        }
        if let Some(t) = tasks
            .iter_mut()
            .find(|t| t.status == TaskStatus::Open && t.assigned_to.as_deref() == Some(&s.worktree))
        {
            t.task.status = TaskStatus::Active;
        }
    }
    // An idle worktree's last queued card has been sent.
    let mut reservations = Vec::new();
    let mut deps = Vec::new();
    for s in sessions.iter().filter(|s| s.state == SessionState::Idle) {
        if let Some(t) = tasks
            .iter()
            .rev()
            .find(|t| t.status == TaskStatus::Open && t.assigned_to.as_deref() == Some(&s.worktree))
        {
            reservations.push(Reservation {
                task_id: t.id,
                worktree: s.worktree.clone(),
            });
        }
    }
    // Some cards in Open wait on the card before them.
    for i in 1..tasks.len() {
        let (before, rest) = tasks.split_at_mut(i);
        let (prev, t) = (&mut before[i - 1], &mut rest[0]);
        if t.id % 11 == 0
            && t.status == TaskStatus::Open
            && t.assigned_to.is_none()
            && prev.status != TaskStatus::Done
        {
            deps.push((t.id, prev.id));
        }
    }
    (tasks, reservations, deps)
}

fn workflow(stage: &str, ordinal: u32, total: u32, done: Option<(u32, u32)>) -> WorkflowState {
    WorkflowState {
        stage: stage.to_string(),
        stage_ordinal: Some(ordinal),
        stage_total: total,
        stage_detail: None,
        work_number: None,
        branch: None,
        branch_mismatch: false,
        done: done.map(|d| d.0),
        total: done.map(|d| d.1),
        pr_url: None,
        complexity: None,
        file_mtime: 0,
        stale: false,
        unreadable: false,
    }
}

fn running_build(done: u32, total: u32, started_at: i64) -> BuildProgress {
    BuildProgress {
        adapter: "ubt".to_string(),
        label: "MyGameEditor".to_string(),
        done,
        total,
        phase: Some("Compile".to_string()),
        state: BuildState::Running,
        started_at,
        eta_secs: None,
        percent: (done * 100 / total.max(1)) as u8,
        message: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fixture_deserialises_into_the_model_types() {
        for (name, json) in FIXTURES {
            let s = Scenario::from_json(json).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!s.projects.is_empty(), "{name} has projects");
            for p in &s.projects {
                for row in &p.sessions {
                    assert_eq!(row.project, p.resolved(), "{name}: session stamped");
                    assert!(
                        p.worktrees.iter().any(|w| w.name == row.worktree),
                        "{name}: session {} has a worktree",
                        row.worktree
                    );
                }
                for row in &p.activity {
                    assert_eq!(row.project, p.resolved(), "{name}: activity stamped");
                }
            }
            if let Some(active) = &s.active {
                assert!(
                    s.projects.iter().any(|p| &p.key == active),
                    "{name}: active"
                );
            }
        }
    }

    #[test]
    fn every_named_scenario_loads() {
        for name in SCENARIOS {
            assert!(Scenario::named(name).is_some(), "{name}");
        }
        assert!(Scenario::named("nope").is_none());
    }

    /// The recovering scenario holds a stable Paused state with one suspended session, for
    /// screenshots and manual runs (the mock's tick leaves Paused alone).
    #[test]
    fn the_recovering_scenario_loads() {
        let s = Scenario::named("recovering").unwrap();
        let r = &s.recovery;
        assert_eq!(r.phase, keitora_surfaces::RecoveryPhase::Paused);
        assert_eq!(
            r.reason.as_deref(),
            Some("Recovery paused after repeated failures")
        );
        assert_eq!(r.reason_code.as_deref(), Some("resume_failed"));
        assert_eq!(r.queue.len(), 1);
        assert_eq!(
            (r.queue[0].project.as_str(), r.queue[0].worktree.as_str()),
            ("proj", "alpha")
        );
        assert!(r.can_resume_now);
        assert_eq!((r.total, r.seq), (1, 1));
        assert_eq!(
            s.projects.len(),
            Scenario::named("normal").unwrap().projects.len()
        );
    }

    #[test]
    fn normal_covers_the_rails_states() {
        let s = Scenario::named("normal").unwrap();
        assert!((3..=4).contains(&s.projects.len()));
        let sessions: Vec<_> = s.projects.iter().flat_map(|p| &p.sessions).collect();
        for state in [
            SessionState::Idle,
            SessionState::Busy,
            SessionState::Waiting,
            SessionState::Offline,
        ] {
            assert!(sessions.iter().any(|x| x.state == state), "{state:?}");
        }
        let worktrees: Vec<_> = s.projects.iter().flat_map(|p| &p.worktrees).collect();
        assert!(worktrees.iter().any(|w| w.terminated));
        assert!(worktrees
            .iter()
            .any(|w| w.status == WorktreeStatus::Missing));
        let acts: Vec<_> = s.projects.iter().flat_map(|p| &p.activity).collect();
        assert!(acts.iter().any(|a| a
            .build
            .as_ref()
            .is_some_and(|b| b.state == BuildState::Running)));
        assert!(acts.iter().any(|a| a
            .workflow
            .as_ref()
            .is_some_and(|w| w.stage == "review_gate" && w.pr_url.is_some())));
        let severities: Vec<_> = s.health.iter().map(|h| h.severity).collect();
        assert!(severities.contains(&keitora_surfaces::Severity::Warn));
        assert!(severities.contains(&keitora_surfaces::Severity::Error));
        assert!(s
            .projects
            .iter()
            .flat_map(|p| &p.drives)
            .any(|d| !d.pending.is_empty()));
    }

    #[test]
    fn offline_and_cold_set_their_premise() {
        let off = Scenario::named("offline").unwrap();
        assert_eq!(off.daemon.state, DaemonState::Disconnected);
        assert!(off.daemon.restartable);
        assert!(!off.recovery.queue.is_empty());
        let cold = Scenario::named("cold").unwrap();
        assert!(cold.cold_ticks > 0);
    }

    #[test]
    fn large_is_twelve_projects_and_deterministic() {
        let a = Scenario::large();
        assert_eq!(a.projects.len(), 12);
        assert_eq!(a.projects[0].worktrees.len(), LARGE_BOARD_WORKTREES);
        assert!(a.projects[1..].iter().all(|p| p.worktrees.len() == 8));
        assert_eq!(a, Scenario::large());
        let keys: std::collections::HashSet<_> = a.projects.iter().map(|p| &p.key).collect();
        assert_eq!(keys.len(), 12);
    }

    /// FNV-1a over a byte string, for pinning generated scenarios.
    fn fnv1a(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    /// The large scenario's recorded perf baselines depend on it staying exactly as built;
    /// this digest of its full debug rendering changes if any field does.
    #[test]
    fn large_is_unchanged_by_the_refactor() {
        let rendered = format!("{:#?}", Scenario::large());
        assert_eq!(
            fnv1a(rendered.as_bytes()),
            0x02b4_f9f3_75c7_2f51,
            "len {}",
            rendered.len()
        );
    }

    #[test]
    fn generated_scenarios_never_repeat_a_pid_or_branch() {
        for a in [Scenario::large(), Scenario::scale(), Scenario::scale_2x()] {
            never_repeats(&a);
        }
    }

    fn never_repeats(a: &Scenario) {
        let mut pids = BTreeSet::new();
        let mut branches = BTreeSet::new();
        let mut current = BTreeSet::new();
        for p in &a.projects {
            for s in &p.sessions {
                if let Some(pid) = s.pid {
                    assert!(pids.insert(pid), "pid {pid} repeats");
                }
                if let Some(id) = s.current_task_id {
                    assert!(current.insert(id), "task {id} repeats");
                }
            }
            for act in &p.activity {
                let b = act.branch.clone().unwrap_or_default();
                assert!(branches.insert(b.clone()), "{b} repeats");
            }
        }
        assert!(pids.len() > 50 && !current.is_empty());
    }

    #[test]
    fn scale_has_eleven_projects_and_62_worktrees() {
        let s = Scenario::scale();
        assert_eq!(s.projects.len(), 11);
        for (i, p) in s.projects.iter().enumerate() {
            assert_eq!(p.key, format!("proj-{:02}", i + 1));
            assert_eq!(p.worktrees.len(), SCALE_WORKTREE_COUNTS[i], "{}", p.key);
        }
        let total: usize = s.projects.iter().map(|p| p.worktrees.len()).sum();
        assert_eq!(total, 62);
    }

    #[test]
    fn scale_2x_has_124_worktrees_with_doubled_counts() {
        let s = Scenario::scale_2x();
        assert_eq!(s.projects.len(), 11);
        for (i, p) in s.projects.iter().enumerate() {
            assert_eq!(p.worktrees.len(), SCALE_WORKTREE_COUNTS[i] * 2, "{}", p.key);
        }
        let total: usize = s.projects.iter().map(|p| p.worktrees.len()).sum();
        assert_eq!(total, 124);
    }

    #[test]
    fn scale_and_scale_2x_are_deterministic() {
        assert_eq!(Scenario::scale(), Scenario::scale());
        assert_eq!(Scenario::scale_2x(), Scenario::scale_2x());
    }

    #[test]
    fn large_still_has_12_projects_and_100_worktrees() {
        let s = Scenario::large();
        assert_eq!(s.projects.len(), 12);
        let total: usize = s.projects.iter().map(|p| p.worktrees.len()).sum();
        assert_eq!(total, 100);
    }

    #[test]
    fn scale_has_no_task_store_and_active_is_proj_01() {
        for s in [Scenario::scale(), Scenario::scale_2x()] {
            assert_eq!(s.active.as_deref(), Some("proj-01"));
            for p in &s.projects {
                assert!(p.tasks.is_none(), "{} has no task store", p.key);
                assert!(p.large_diff.is_empty(), "{} has no large diff", p.key);
            }
        }
    }

    #[test]
    fn shape_reports_counts_and_none_for_unknown() {
        assert_eq!(
            shape("large"),
            Some(Shape {
                projects: 12,
                worktrees: 100
            })
        );
        assert_eq!(
            shape("scale"),
            Some(Shape {
                projects: 11,
                worktrees: 62
            })
        );
        assert_eq!(
            shape("scale-2x"),
            Some(Shape {
                projects: 11,
                worktrees: 124
            })
        );
        assert_eq!(shape("nope"), None);
    }

    #[test]
    fn every_task_store_hangs_together() {
        for name in SCENARIOS {
            let s = Scenario::named(name).unwrap();
            for p in &s.projects {
                p.validate_tasks()
                    .unwrap_or_else(|e| panic!("{name}/{}: {e}", p.key));
            }
        }
    }

    #[test]
    fn validation_catches_a_broken_store() {
        let s = Scenario::named("normal").unwrap();
        let mut p = s.projects[0].clone();
        p.reservations.push(Reservation {
            task_id: 18,
            worktree: "alpha".into(),
        });
        assert!(p.validate_tasks().unwrap_err().contains("#18"));
        let mut p = s.projects[0].clone();
        p.deps.push((18, 999));
        assert!(p.validate_tasks().unwrap_err().contains("missing #999"));
        let mut p = s.projects[0].clone();
        p.deps.push((18, 18));
        assert!(p.validate_tasks().unwrap_err().contains("itself"));
        let mut p = s.projects[0].clone();
        // #21 already depends on #18; #18 on #21 closes a cycle.
        p.deps.push((18, 21));
        assert!(p.validate_tasks().unwrap_err().contains("cycle"));
        let mut p = s.projects[1].clone();
        p.reservations.push(Reservation {
            task_id: 1,
            worktree: "main".into(),
        });
        assert!(p.validate_tasks().is_err());
    }

    /// The board project of the normal scenario has a task for each case a card draws.
    #[test]
    fn normal_covers_the_boards_cases() {
        let s = Scenario::named("normal").unwrap();
        let p = &s.projects[0];
        assert_eq!(p.key, "my-game");
        let tasks = p.tasks.as_ref().unwrap();
        let t = |id: i64| tasks.iter().find(|t| t.id == id).unwrap();
        let state = |wt: &str| p.sessions.iter().find(|s| s.worktree == wt).unwrap().state;
        let sent = |id: i64| p.reservations.iter().any(|r| r.task_id == id);

        // Every priority, a tag-rich card, a blocked one, done, cancelled and backlog.
        for pr in [
            Priority::Low,
            Priority::Normal,
            Priority::High,
            Priority::Urgent,
        ] {
            assert!(tasks.iter().any(|t| t.priority == pr), "{pr:?}");
        }
        assert!(tasks.iter().any(|t| t.tags.len() > 3));
        assert!(tasks
            .iter()
            .any(|t| t.is_blocked() && t.assigned_to.is_none()));
        for st in [TaskStatus::Done, TaskStatus::Cancelled, TaskStatus::Backlog] {
            assert!(tasks.iter().any(|t| t.status == st), "{st:?}");
        }
        // Queued on a busy row: open, assigned, not sent.
        assert_eq!(state("main"), SessionState::Busy);
        assert_eq!(t(15).assigned_to.as_deref(), Some("main"));
        assert!(t(15).status == TaskStatus::Open && !sent(15));
        // Ready: the front reserved card on an idle row, not sent.
        assert_eq!(state("bravo"), SessionState::Idle);
        assert_eq!(t(16).assigned_to.as_deref(), Some("bravo"));
        assert!(t(16).priority.rank() < t(24).priority.rank() && !sent(16));
        // Sent.
        assert!(sent(17) && t(17).status == TaskStatus::Open);
        // Active.
        assert_eq!(t(12).status, TaskStatus::Active);
        // An offline worktree with no cards.
        assert_eq!(state("charlie"), SessionState::Offline);
        assert!(!tasks
            .iter()
            .any(|t| t.assigned_to.as_deref() == Some("charlie")));
    }

    #[test]
    fn a_task_store_drives_the_rails_active_tasks() {
        let s = Scenario::named("normal").unwrap();
        let p = &s.projects[0];
        let active: Vec<(&str, i64)> = p
            .active_tasks
            .iter()
            .map(|a| (a.worktree.as_str(), a.id))
            .collect();
        assert_eq!(active, [("alpha", 14), ("main", 12)]);
        let current: Vec<Option<i64>> = p.sessions.iter().map(|s| s.current_task_id).collect();
        assert_eq!(current, [Some(12), Some(14), None, None]);
        // Without a store, the fixture's own list stands.
        let core = s.projects.iter().find(|p| p.key == "proj").unwrap();
        assert!(core.tasks.is_none());
        assert_eq!(core.active_tasks.len(), 1);
    }

    #[test]
    fn sync_keeps_each_worktrees_lowest_active_task() {
        let mut p = Scenario::named("normal").unwrap().projects[0].clone();
        let set = |p: &mut ProjectFixture, id: i64, st: TaskStatus| {
            let tasks = p.tasks.as_mut().unwrap();
            tasks.iter_mut().find(|t| t.id == id).unwrap().task.status = st;
        };
        set(&mut p, 15, TaskStatus::Active);
        set(&mut p, 12, TaskStatus::Done);
        p.sync_tasks();
        let main = p
            .active_tasks
            .iter()
            .find(|a| a.worktree == "main")
            .unwrap();
        assert_eq!(main.id, 15);
        set(&mut p, 12, TaskStatus::Active);
        p.sync_tasks();
        let main = p
            .active_tasks
            .iter()
            .find(|a| a.worktree == "main")
            .unwrap();
        assert_eq!(
            (main.id, main.title.as_str()),
            (12, "Speed up the asset cooker")
        );
    }

    #[test]
    fn large_has_a_two_hundred_task_board_across_twelve_worktrees() {
        let s = Scenario::large();
        let p = &s.projects[0];
        let tasks = p.tasks.as_ref().unwrap();
        assert_eq!(tasks.len() as i64, LARGE_BOARD_TASKS);
        let assigned: BTreeSet<&str> = tasks
            .iter()
            .filter(|t| !t.status.is_terminal())
            .filter_map(|t| t.assigned_to.as_deref())
            .collect();
        assert_eq!(assigned.len(), LARGE_BOARD_WORKTREES);
        for st in [
            TaskStatus::Open,
            TaskStatus::Active,
            TaskStatus::Backlog,
            TaskStatus::Done,
            TaskStatus::Cancelled,
        ] {
            assert!(tasks.iter().any(|t| t.status == st), "{st:?}");
        }
        assert!(tasks.iter().any(|t| t.is_blocked()));
        assert!(tasks.iter().any(|t| t.tags.len() == 4));
        assert!(!p.reservations.is_empty());
        assert!(!p.active_tasks.is_empty());
        assert!(s.projects[1..].iter().all(|p| p.tasks.is_none()));
    }
}
