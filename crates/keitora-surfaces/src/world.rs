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
    /// A Test home fills this worktree with the wide synthetic tree (thousands of empty
    /// directories, the shape of a large game checkout). The mock ignores it.
    pub wide: bool,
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

/// Worktrees per project in the scale world: 11 projects, 62 worktrees in all, each count
/// including the project's main worktree. The mock `scale` scenario and the scale Test home
/// are both built from this one list.
pub const SCALE_WORKTREE_COUNTS: [usize; 11] = [4, 5, 6, 7, 4, 5, 6, 7, 5, 6, 7];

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
    /// The branch the file names: `None` is the worktree's own branch
    /// ([`World::branch_of`]); `Some` is a stale name that may differ from it.
    pub branch: Option<String>,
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
    key: &str,
    id: i64,
    title: &str,
    priority: Priority,
    status: TaskStatus,
    to: Option<&str>,
) -> WorldTask {
    WorldTask {
        key: key.into(),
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
        branch: None,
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
        wide: false,
    }
}

/// The six-task store of project `key`: #1 open; #2 open and blocked by #1; #3 active on
/// `claimer`; #4 done by `finisher`; #5 in the backlog; #6 open and dispatched to `finisher`.
fn project_tasks(
    key: &str,
    claimer: &str,
    finisher: &str,
) -> (Vec<WorldTask>, Vec<(String, i64, i64)>) {
    use Priority::{High, Low, Normal};
    use TaskStatus::{Active, Backlog, Done, Open};
    let tasks = vec![
        task(key, 1, "Write the parser", Normal, Open, None),
        task(key, 2, "Wire the parser in", Normal, Open, None),
        task(key, 3, "Fix the build", High, Active, Some(claimer)),
        task(key, 4, "Ship the docs", Low, Done, Some(finisher)),
        task(key, 5, "Someday", Low, Backlog, None),
        WorldTask {
            dispatched: true,
            ..task(key, 6, "Review the change", Normal, Open, Some(finisher))
        },
    ];
    (tasks, vec![(key.into(), 2, 1)])
}

/// The workflow file of scale worktree ordinal `k`: its stage and a stale branch name
/// (`None`: its own branch), or `None` for no file.
fn scale_workflow(k: usize) -> Option<(&'static str, Option<&'static str>)> {
    const STAGES: [&str; 4] = ["plan", "implementing", "testing", "review_gate"];
    match k % 4 {
        0 => None,
        3 => Some(("implementing", Some("old-work"))),
        _ => Some((STAGES[(k / 4) % 4], None)),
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
        let (tasks, deps) = project_tasks("proj", "alpha", "proj");
        self.tasks = tasks;
        self.deps = deps;
        self
    }

    /// The live-shaped scale world: 11 projects (`proj-01` .. `proj-11`) with
    /// [`SCALE_WORKTREE_COUNTS`] worktrees each (62 in all, the main one named after its
    /// project, the rest `wt-1`, `wt-2`, ...), `proj-01` active. Worktree ordinal `k`
    /// (projects in order, main first) sets its workflow file: `k % 4 == 0` has none, 1 and 2
    /// match the worktree's branch (stage cycling with `k / 4`), 3 names the stale branch
    /// `old-work` (16 / 31 / 15 in all). A worktree is wide when its project index is even
    /// and its own index 0 or 3; every project's second worktree has changes to diff. Each
    /// project has the task store [`World::with_tasks`] gives `proj`, with `wt-1` working
    /// what `alpha` does there. No sessions.
    pub fn scale() -> World {
        let mut projects = Vec::new();
        let mut workflows = Vec::new();
        let (mut tasks, mut deps) = (Vec::new(), Vec::new());
        let mut k = 0usize;
        for (p, count) in SCALE_WORKTREE_COUNTS.iter().enumerate() {
            let key = format!("proj-{:02}", p + 1);
            let mut worktrees = Vec::new();
            for w in 0..*count {
                let name = if w == 0 {
                    key.clone()
                } else {
                    format!("wt-{w}")
                };
                if let Some((stage, branch)) = scale_workflow(k) {
                    workflows.push(WorldWorkflow {
                        key: key.clone(),
                        worktree: name.clone(),
                        stage: stage.into(),
                        branch: branch.map(str::to_string),
                    });
                }
                worktrees.push(WorldWorktree {
                    changes: w == 1,
                    wide: p % 2 == 0 && (w == 0 || w == 3),
                    ..wt(&name, WorktreeStatus::Available)
                });
                k += 1;
            }
            let (t, d) = project_tasks(&key, "wt-1", &key);
            tasks.extend(t);
            deps.extend(d);
            projects.push(WorldProject {
                key: key.clone(),
                resolved_name: key,
                worktrees,
            });
        }
        World {
            projects,
            active: Some("proj-01".into()),
            sessions: Vec::new(),
            workflows,
            server: true,
            tasks,
            deps,
            drives: Vec::new(),
        }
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

    /// The branch the workflow file of `worktree` of the project registered as `key` names:
    /// its own branch unless the file names another. `None` without a file.
    pub fn workflow_branch(&self, key: &str, worktree: &str) -> Option<String> {
        let w = self
            .workflows
            .iter()
            .find(|w| w.key == key && w.worktree == worktree)?;
        Some(
            w.branch
                .clone()
                .unwrap_or_else(|| World::branch_of(self.project(key), worktree)),
        )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_worktree_counts_total_62() {
        assert_eq!(SCALE_WORKTREE_COUNTS.len(), 11);
        assert_eq!(SCALE_WORKTREE_COUNTS.iter().sum::<usize>(), 62);
    }

    fn scale_workflows(w: &World) -> (usize, usize, usize) {
        let (mut absent, mut matching, mut mismatched) = (0, 0, 0);
        for p in &w.projects {
            for wt in &p.worktrees {
                match w.workflow_branch(&p.key, &wt.name) {
                    None => absent += 1,
                    Some(b) if b == World::branch_of(p, &wt.name) => matching += 1,
                    Some(_) => mismatched += 1,
                }
            }
        }
        (absent, matching, mismatched)
    }

    #[test]
    fn scale_world_has_11_projects_and_62_worktrees_matching_the_constant() {
        let w = World::scale();
        assert_eq!(w.projects.len(), 11);
        let counts: Vec<usize> = w.projects.iter().map(|p| p.worktrees.len()).collect();
        assert_eq!(counts, SCALE_WORKTREE_COUNTS);
        assert_eq!(counts.iter().sum::<usize>(), 62);
        assert_eq!(w.projects[0].key, "proj-01");
        assert_eq!(w.projects[10].key, "proj-11");
        assert!(w.projects.iter().all(|p| p.resolved_name == p.key));
        assert_eq!(w.active.as_deref(), Some("proj-01"));
        assert!(w.sessions.is_empty());
    }

    #[test]
    fn scale_workflow_classes_are_16_31_15() {
        assert_eq!(scale_workflows(&World::scale()), (16, 31, 15));
    }

    #[test]
    fn scale_has_12_wide_worktrees_at_the_listed_ordinals() {
        let w = World::scale();
        let wide: Vec<usize> = w
            .projects
            .iter()
            .flat_map(|p| &p.worktrees)
            .enumerate()
            .filter(|(_, wt)| wt.wide)
            .map(|(k, _)| k)
            .collect();
        assert_eq!(wide, [0, 3, 9, 12, 22, 25, 31, 34, 44, 47, 55, 58]);
    }

    #[test]
    fn scale_worktrees_are_named_wt_n_and_available() {
        let w = World::scale();
        for p in &w.projects {
            assert_eq!(p.worktrees[0].name, p.key);
            for (i, wt) in p.worktrees.iter().enumerate().skip(1) {
                assert_eq!(wt.name, format!("wt-{i}"));
            }
            assert!(p
                .worktrees
                .iter()
                .all(|wt| wt.status == WorktreeStatus::Available));
        }
    }

    #[test]
    fn scale_changes_on_w1_only() {
        let w = World::scale();
        let changed: Vec<&str> = w
            .projects
            .iter()
            .flat_map(|p| &p.worktrees)
            .filter(|wt| wt.changes)
            .map(|wt| wt.name.as_str())
            .collect();
        assert_eq!(changed.len(), 11);
        assert!(changed.iter().all(|name| *name == "wt-1"));
    }

    #[test]
    fn scale_tasks_exist_in_every_project_with_id_1() {
        let w = World::scale();
        for p in &w.projects {
            let tasks = w.tasks_of(&p.key);
            assert_eq!(tasks.len(), 6, "{}", p.key);
            assert_eq!(tasks[0].id, 1);
            assert_eq!(tasks[2].assigned_to.as_deref(), Some("wt-1"));
            assert_eq!(tasks[3].assigned_to.as_deref(), Some(p.key.as_str()));
        }
        assert_eq!(w.deps.len(), 11);
    }

    #[test]
    fn workflow_branch_none_means_own_branch() {
        let mut w = World::standard();
        assert_eq!(w.workflow_branch("proj", "alpha").as_deref(), Some("alpha"));
        assert_eq!(w.workflow_branch("proj", "proj"), None);
        w.workflows[0].branch = Some("old-work".into());
        assert_eq!(
            w.workflow_branch("proj", "alpha").as_deref(),
            Some("old-work")
        );
    }
}
