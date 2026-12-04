//! The pure parts of the board's `tasks.ts`: the project-stamp guard and the per-project
//! board cache. The task types are in `keitora_surfaces::tasks`.

use std::collections::HashMap;

use keitora_surfaces::tasks::{BoardSnapshot, TaskWithDeps};

/// The tasks of `resp` when it describes `active_project`; `None` when there is no
/// response or project yet, or when the response is from another project (a late load
/// from a project the user already switched away from).
pub fn tasks_for_project<'a>(
    resp: Option<&'a BoardSnapshot>,
    active_project: Option<&str>,
) -> Option<&'a Vec<TaskWithDeps>> {
    let (resp, active) = (resp?, active_project?);
    (resp.project == active).then_some(&resp.tasks)
}

/// The last-known board per project, for an instant board on switch-back. Lives for the
/// process; there are only a handful of projects.
#[derive(Default, Clone, Debug)]
pub struct TaskCache {
    store: HashMap<String, Vec<TaskWithDeps>>,
}

impl TaskCache {
    #[cfg(test)]
    pub fn new() -> Self {
        TaskCache::default()
    }

    pub fn get(&self, project: &str) -> Option<&[TaskWithDeps]> {
        self.store.get(project).map(Vec::as_slice)
    }

    /// Stores its own copy, so later changes to the source can't reach the cache.
    pub fn set(&mut self, project: &str, tasks: &[TaskWithDeps]) {
        self.store.insert(project.to_string(), tasks.to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::tasks::{Task, TaskStatus};

    fn make_task(id: i64) -> TaskWithDeps {
        let mut t = Task::new(id, &format!("task {id}"), TaskStatus::Open);
        t.created_at = "2026-06-29T00:00:00Z".into();
        t.updated_at = "2026-06-29T00:00:00Z".into();
        TaskWithDeps::new(t)
    }

    fn make_response(project: &str, ids: &[i64]) -> BoardSnapshot {
        BoardSnapshot {
            project: project.into(),
            tasks: ids.iter().map(|&id| make_task(id)).collect(),
            reservations: Vec::new(),
        }
    }

    fn ids(tasks: &[TaskWithDeps]) -> Vec<i64> {
        tasks.iter().map(|t| t.id).collect()
    }

    // ── tasksForProject ──────────────────────────────────────────────────────

    #[test]
    fn tasks_for_project_returns_the_tasks_for_the_active_project() {
        let resp = make_response("projA", &[1, 2]);
        let out = tasks_for_project(Some(&resp), Some("projA")).unwrap();
        assert!(std::ptr::eq(out, &resp.tasks));
        assert_eq!(ids(out), [1, 2]);
    }

    #[test]
    fn tasks_for_project_drops_a_response_from_another_project() {
        let resp = make_response("projB", &[9]);
        assert!(tasks_for_project(Some(&resp), Some("projA")).is_none());
    }

    #[test]
    fn tasks_for_project_is_none_without_a_response() {
        assert!(tasks_for_project(None, Some("projA")).is_none());
    }

    #[test]
    fn tasks_for_project_is_none_without_an_active_project() {
        let resp = make_response("projA", &[1]);
        assert!(tasks_for_project(Some(&resp), None).is_none());
    }

    #[test]
    fn tasks_for_project_passes_a_matching_empty_response_through() {
        let resp = make_response("projA", &[]);
        assert_eq!(
            tasks_for_project(Some(&resp), Some("projA")),
            Some(&Vec::new())
        );
    }

    // ── TaskCache ────────────────────────────────────────────────────────────

    #[test]
    fn task_cache_round_trips_a_board() {
        let mut cache = TaskCache::new();
        cache.set("projA", &[make_task(1)]);
        assert_eq!(ids(cache.get("projA").unwrap()), [1]);
    }

    #[test]
    fn task_cache_is_empty_for_an_unseen_project() {
        assert!(TaskCache::new().get("nope").is_none());
    }

    #[test]
    fn task_cache_isolates_projects() {
        let mut cache = TaskCache::new();
        cache.set("projA", &[make_task(1)]);
        cache.set("projB", &[make_task(2), make_task(3)]);
        assert_eq!(ids(cache.get("projA").unwrap()), [1]);
        assert_eq!(ids(cache.get("projB").unwrap()), [2, 3]);
    }

    #[test]
    fn task_cache_keeps_its_own_copy() {
        let mut cache = TaskCache::new();
        let mut source = vec![make_task(1)];
        cache.set("projA", &source);
        source.push(make_task(2));
        assert_eq!(ids(cache.get("projA").unwrap()), [1]);
    }
}
