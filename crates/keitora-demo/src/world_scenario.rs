//! A registry [`World`] as a mock scenario, for the contract runs and the tests that
//! load the shared world.

use crate::mock::mock_drive;
use crate::scenario::Scenario;
use keitora_surfaces::WorktreeStatus;
use keitora_surfaces::{World, APP_ACTOR};
use serde_json::json;

/// When a world's drives were bound, as the mock shows it.
const WORLD_SINCE: &str = "2026-01-01T12:00:00Z";

impl Scenario {
    /// The world as a mock scenario: no cold switch, no delays, a connected daemon.
    pub fn from_world(world: &World) -> Scenario {
        let projects: Vec<_> = world
            .projects
            .iter()
            .map(|p| {
                let root = format!("D:/repos/{}", p.key);
                let worktrees: Vec<_> = p
                    .worktrees
                    .iter()
                    .enumerate()
                    .map(|(i, w)| {
                        let path = if i == 0 {
                            root.clone()
                        } else {
                            format!("D:/repos/{}-wt/{}", p.key, w.name)
                        };
                        json!({ "name": w.name, "path": path, "status": w.status, "cli": "claude" })
                    })
                    .collect();
                let drives = world.drives_of(&p.key);
                let driver_of = |wt: &str| {
                    drives
                        .iter()
                        .find(|d| d.driven == wt)
                        .map(|d| d.driver.clone())
                };
                let sessions: Vec<_> = world
                    .sessions_of(&p.key)
                    .into_iter()
                    .map(|s| {
                        json!({
                            "worktree": s.worktree, "state": s.state,
                            "driven_by": driver_of(&s.worktree),
                        })
                    })
                    .collect();
                let activity: Vec<_> = p
                    .worktrees
                    .iter()
                    .filter(|w| w.status == WorktreeStatus::Available)
                    .map(|w| {
                        let branch = World::branch_of(p, &w.name);
                        let workflow = world.stage_of(&p.key, &w.name).map(|stage| {
                            json!({
                                "stage": stage, "stageTotal": 0, "branch": branch,
                                "branchMismatch": false, "fileMtime": 0, "stale": false,
                                "unreadable": false,
                            })
                        });
                        json!({
                            "project": p.resolved_name, "worktree": w.name, "cli": "claude",
                            "branch": branch,
                            "workflow": workflow, "working": false,
                        })
                    })
                    .collect();
                let drives: Vec<_> = drives
                    .iter()
                    .map(|d| mock_drive(&d.driver, &d.driven, d.pending, WORLD_SINCE))
                    .collect();
                let mut project = json!({
                    "key": p.key, "resolved_name": p.resolved_name, "root": root,
                    "worktrees": worktrees, "sessions": sessions, "activity": activity,
                    "drives": drives,
                });
                let tasks = world.tasks_of(&p.key);
                if !tasks.is_empty() {
                    project["tasks"] = tasks
                        .iter()
                        .map(|t| {
                            json!({
                                "id": t.id, "title": t.title, "status": t.status,
                                "priority": t.priority, "assigned_to": t.assigned_to,
                                "created_by": APP_ACTOR,
                            })
                        })
                        .collect();
                    project["deps"] = world
                        .deps
                        .iter()
                        .filter(|(k, _, _)| *k == p.key)
                        .map(|(_, task, on)| json!([task, on]))
                        .collect();
                    project["reservations"] = tasks
                        .iter()
                        .filter(|t| t.dispatched)
                        .map(|t| json!({ "task_id": t.id, "worktree": t.assigned_to }))
                        .collect();
                    project["logs"] = tasks
                        .iter()
                        .map(|t| {
                            let created = json!({
                                "created_at": "2026-01-01 12:00:00", "worktree": APP_ACTOR,
                                "action": "created", "detail": "",
                            });
                            (t.id.to_string(), json!([created]))
                        })
                        .collect::<serde_json::Map<_, _>>()
                        .into();
                }
                project
            })
            .collect();
        let (daemon, stats) = if world.server {
            (
                json!({ "state": "Connected", "pid": 4242, "started_at": 1_792_144_800,
                        "session_count": 0, "daemon_version": 22, "restartable": false }),
                json!({ "running": true, "pid": 4242, "uptime_secs": 60, "cpu_percent": 1.0,
                        "mem_bytes": 1024, "version": "0.9.5" }),
            )
        } else {
            (
                json!({ "state": "NeverStarted", "session_count": 0, "restartable": false }),
                json!({ "running": false }),
            )
        };
        let world = json!({
            "now_ms": 1_792_152_000_000_i64,
            "home_dir": "C:/Users/x",
            "active": world.active,
            "cold_ticks": 0,
            "daemon": daemon,
            "stats": stats,
            "deps": { "herdr_installed": true, "floor": { "type": "ok" },
                      "platform": "windows-x86_64", "run": { "type": "idle" } },
            "projects": projects,
        });
        Scenario::from_json(&world.to_string()).expect("the contract world is a valid scenario")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::SessionState;

    #[test]
    fn the_scenario_carries_each_project_s_hook_rows() {
        let world = World::standard();
        let scenario = Scenario::from_world(&world);
        let rows: Vec<(String, String, SessionState)> = scenario
            .projects
            .iter()
            .flat_map(|p| {
                p.sessions
                    .iter()
                    .map(|s| (s.project.clone(), s.worktree.clone(), s.state))
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("proj-core".into(), "proj".into(), SessionState::Idle),
                ("proj-core".into(), "alpha".into(), SessionState::Busy),
                ("shared-tools".into(), "bravo".into(), SessionState::Waiting),
            ]
        );
        assert!(scenario
            .projects
            .iter()
            .flat_map(|p| &p.sessions)
            .all(|s| !s.stale));
    }

    #[test]
    fn a_world_s_drives_reach_the_scenario() {
        let scenario =
            Scenario::from_world(&World::standard().with_drive("proj", "proj", "alpha", 2));
        let proj = scenario.projects.iter().find(|p| p.key == "proj").unwrap();
        assert_eq!(proj.drives.len(), 1);
        let d = &proj.drives[0];
        assert_eq!((d.driver.as_str(), d.driven.as_str()), ("proj", "alpha"));
        assert_eq!(d.pending.len(), 2);
        let alpha = proj
            .sessions
            .iter()
            .find(|s| s.worktree == "alpha")
            .unwrap();
        assert_eq!(alpha.driven_by.as_deref(), Some("proj"));
    }

    #[test]
    fn a_world_with_tasks_is_a_valid_board_for_the_mock() {
        let scenario = Scenario::from_world(&World::standard().with_tasks());
        let proj = scenario.projects.iter().find(|p| p.key == "proj").unwrap();
        let tasks = proj.tasks.as_ref().unwrap();
        assert_eq!(tasks.len(), 6);
        let two = tasks.iter().find(|t| t.id == 2).unwrap();
        assert_eq!(two.blocked_by, [1], "the dependency is derived");
        assert_eq!(proj.reservations.len(), 1);
        let alpha = proj
            .sessions
            .iter()
            .find(|s| s.worktree == "alpha")
            .unwrap();
        assert_eq!(
            alpha.current_task_id,
            Some(3),
            "the active task is the lane's"
        );
        assert!(proj.logs.values().all(|l| l[0].action == "created"));
    }
}
