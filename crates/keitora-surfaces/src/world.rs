//! A small registry world (projects, their worktrees, the active one) that both the mock
//! and the real backend can be loaded with: the mock as a scenario, the real backend as a
//! Test home on disk. The contract suites run over it, and the default Test home is built
//! from [`World::standard`].

use crate::tasks::{Priority, TaskStatus};
use crate::{SessionState, WorktreeStatus};

/// One worktree of a [`WorldProject`].
#[derive(Clone, Debug, PartialEq)]
pub struct WorldWorktree {
    pub name: String,
    /// `Available` (a real folder) or `Missing` (configured, no folder).
    pub status: WorktreeStatus,
    /// The worktree has changes to diff against its project's `main`: a Test home commits and
    /// leaves a fixed set of placeholder edits in it. The mock's diffs are its own and ignore
    /// this.
    pub changes: bool,
}

/// One registered project. Its first worktree is the main one, named after the project's
/// folder.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldProject {
    /// The registry key.
    pub key: String,
    /// `[project].name`.
    pub resolved_name: String,
    pub worktrees: Vec<WorldWorktree>,
}

/// One worktree's session as its agent's hooks last wrote it (a row in its project's task
/// DB). Only for configured worktrees.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldSession {
    /// The project's registry key.
    pub key: String,
    pub worktree: String,
    pub state: SessionState,
}

/// One drive binding, as a CLI `keitora drive` leaves it: `driver` drives `driven` (both
/// worktrees of the project registered as `key`), and the driven agent's hook has filed
/// `pending` permission prompts to run a command, none answered yet.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldDrive {
    pub key: String,
    pub driver: String,
    pub driven: String,
    pub pending: u32,
}

/// The file name of the Claude transcript every world holds for its active project's main
/// worktree (a transfer preview of that worktree names it).
pub const MAIN_TRANSCRIPT_FILE: &str = "00000000-0000-4000-8000-000000000000.jsonl";

/// The first line the user typed in that transcript.
pub const MAIN_TRANSCRIPT_FIRST_LINE: &str = "Fix the failing build";

/// The actor the app writes tasks as.
pub const APP_ACTOR: &str = "keitora";

/// One task in a project's task store, as the app created it and the named worktree
/// later worked it.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldTask {
    /// The project's registry key.
    pub key: String,
    /// The task id: tasks are created in id order, from 1.
    pub id: i64,
    pub title: String,
    pub priority: Priority,
    pub status: TaskStatus,
    /// The worktree that claimed (an active or done task) or was sent (a dispatched one)
    /// the task.
    pub assigned_to: Option<String>,
    /// The task was dispatched to `assigned_to` and is still reserved there.
    pub dispatched: bool,
}

/// A worktree's `/workflow` stage, as its `WORKFLOW_STATE.json` records it.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldWorkflow {
    /// The project's registry key.
    pub key: String,
    pub worktree: String,
    pub stage: String,
}

/// The world every backend under contract is loaded with: registered projects in display
/// order, the active one's key (which may name no project: a stale registry), the
/// sessions the hooks have written, the worktrees' workflow stages, and whether a herdr
/// server runs.
#[derive(Clone, Debug, PartialEq)]
pub struct World {
    pub projects: Vec<WorldProject>,
    pub active: Option<String>,
    pub sessions: Vec<WorldSession>,
    pub workflows: Vec<WorldWorkflow>,
    /// A herdr server runs (connected). Without one nothing is restartable and no session
    /// is confirmed.
    pub server: bool,
    /// The projects' task stores (empty unless [`World::with_tasks`]).
    pub tasks: Vec<WorldTask>,
    /// Dependency edges `(project key, task, depends on)`.
    pub deps: Vec<(String, i64, i64)>,
    /// The drive bindings (none unless [`World::with_drive`]).
    pub drives: Vec<WorldDrive>,
}

fn task(
    id: i64,
    title: &str,
    priority: Priority,
    status: TaskStatus,
    to: Option<&str>,
) -> WorldTask {
    WorldTask {
        key: "proj".into(),
        id,
        title: title.into(),
        priority,
        status,
        assigned_to: to.map(str::to_string),
        dispatched: false,
    }
}

fn workflow(key: &str, worktree: &str, stage: &str) -> WorldWorkflow {
    WorldWorkflow {
        key: key.into(),
        worktree: worktree.into(),
        stage: stage.into(),
    }
}

fn session(key: &str, worktree: &str, state: SessionState) -> WorldSession {
    WorldSession {
        key: key.into(),
        worktree: worktree.into(),
        state,
    }
}

fn wt(name: &str, status: WorktreeStatus) -> WorldWorktree {
    WorldWorktree {
        name: name.into(),
        status,
        changes: false,
    }
}

/// An available worktree with changes to diff.
fn changed(name: &str) -> WorldWorktree {
    WorldWorktree {
        changes: true,
        ..wt(name, WorktreeStatus::Available)
    }
}

impl World {
    /// Three projects: `proj` (resolved `proj-core`, a second worktree with changes to diff
    /// and a missing one), `other-proj`, and `shared-tools` (one more worktree); `proj`
    /// active. Hooks have written `proj` idle, `alpha` busy and `bravo` waiting; `alpha` is
    /// implementing and `bravo` testing; a herdr server runs.
    pub fn standard() -> World {
        use WorktreeStatus::{Available, Missing};
        World {
            projects: vec![
                WorldProject {
                    key: "proj".into(),
                    resolved_name: "proj-core".into(),
                    worktrees: vec![
                        wt("proj", Available),
                        changed("alpha"),
                        wt("charlie", Missing),
                    ],
                },
                WorldProject {
                    key: "other-proj".into(),
                    resolved_name: "other-proj".into(),
                    worktrees: vec![wt("other-proj", Available)],
                },
                WorldProject {
                    key: "shared-tools".into(),
                    resolved_name: "shared-tools".into(),
                    worktrees: vec![wt("shared-tools", Available), wt("bravo", Available)],
                },
            ],
            active: Some("proj".into()),
            sessions: vec![
                session("proj", "proj", SessionState::Idle),
                session("proj", "alpha", SessionState::Busy),
                session("shared-tools", "bravo", SessionState::Waiting),
            ],
            workflows: vec![
                workflow("proj", "alpha", "implementing"),
                workflow("shared-tools", "bravo", "testing"),
            ],
            server: true,
            tasks: Vec::new(),
            deps: Vec::new(),
            drives: Vec::new(),
        }
    }

    /// This world with `driver` driving `driven` in the project registered as `key`, and
    /// `pending` prompts waiting on it.
    pub fn with_drive(mut self, key: &str, driver: &str, driven: &str, pending: u32) -> World {
        self.drives.push(WorldDrive {
            key: key.into(),
            driver: driver.into(),
            driven: driven.into(),
            pending,
        });
        self
    }

    /// The drive bindings of the project registered as `key`.
    pub fn drives_of(&self, key: &str) -> Vec<&WorldDrive> {
        self.drives.iter().filter(|d| d.key == key).collect()
    }

    /// This world with a task store in `proj`: #1 open; #2 open and blocked by #1; #3
    /// active on `alpha` (its session's current task); #4 done by `proj`; #5 in the
    /// backlog; #6 open and dispatched to `proj`, still reserved there.
    pub fn with_tasks(mut self) -> World {
        use Priority::{High, Low, Normal};
        use TaskStatus::{Active, Backlog, Done, Open};
        self.tasks = vec![
            task(1, "Write the parser", Normal, Open, None),
            task(2, "Wire the parser in", Normal, Open, None),
            task(3, "Fix the build", High, Active, Some("alpha")),
            task(4, "Ship the docs", Low, Done, Some("proj")),
            task(5, "Someday", Low, Backlog, None),
            WorldTask {
                dispatched: true,
                ..task(6, "Review the change", Normal, Open, Some("proj"))
            },
        ];
        self.deps = vec![("proj".into(), 2, 1)];
        self
    }

    /// The tasks of the project registered as `key`, in id order.
    pub fn tasks_of(&self, key: &str) -> Vec<&WorldTask> {
        self.tasks.iter().filter(|t| t.key == key).collect()
    }

    /// This world with no herdr server running.
    pub fn without_server(mut self) -> World {
        self.server = false;
        self
    }

    /// The branch checked out in `worktree` of `project`: `main` in the main worktree,
    /// the worktree's own name in the others (as `git worktree add -b` made them).
    pub fn branch_of(project: &WorldProject, worktree: &str) -> String {
        if project
            .worktrees
            .first()
            .is_some_and(|w| w.name == worktree)
        {
            "main".into()
        } else {
            worktree.into()
        }
    }

    /// The workflow stage of `worktree` of the project registered as `key`, if any.
    pub fn stage_of(&self, key: &str, worktree: &str) -> Option<&str> {
        self.workflows
            .iter()
            .find(|w| w.key == key && w.worktree == worktree)
            .map(|w| w.stage.as_str())
    }

    /// The sessions of the project registered as `key`.
    pub fn sessions_of(&self, key: &str) -> Vec<&WorldSession> {
        self.sessions.iter().filter(|s| s.key == key).collect()
    }

    /// This world with `active` as the active key.
    pub fn with_active(mut self, active: Option<&str>) -> World {
        self.active = active.map(str::to_string);
        self
    }

    pub fn keys(&self) -> Vec<String> {
        self.projects.iter().map(|p| p.key.clone()).collect()
    }

    /// The project registered as `key`.
    pub fn project(&self, key: &str) -> &WorldProject {
        self.projects.iter().find(|p| p.key == key).unwrap()
    }
}
