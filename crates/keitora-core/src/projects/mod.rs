//! The project registry and worktrees: which projects are registered, their worktrees, and
//! the cached views of both that the rest of the backend reads.
//!
//! - [`summary`]: a registered project as the UI lists it.
//! - [`worktrees`]: a project's worktree views, discovery, and worktree-list writes.
//! - [`overview`]: every project's rail state at once.
//! - [`registry`]: registry writes (order, active project, onboarding, removal) and change events.
//! - [`open`]: resolving a worktree's folder and starting a shell there.
//! - [`stores`]: the cached registry snapshot and shared read-only task-DB handles.
//!
//! Session state is not owned here: the views read it through [`SessionSource`], which
//! the host implements over its session layer.

use std::collections::HashSet;

use keitora_tasks::{LocalStore, ProjectConfig, WorktreeSession};

pub mod open;
pub mod overview;
pub mod registry;
pub mod sessions;
pub mod stores;
pub mod summary;
pub mod worktrees;

pub use overview::{project_overviews, projects_overview, ProjectOverview};
pub use summary::{
    current_project, list_projects, project_summaries, project_summary, ProjectSummary,
};
pub use worktrees::{ProjectWorktrees, WorktreeView};

/// What the project views need from the session layer.
pub trait SessionSource: Send + Sync {
    /// Worktree names of `project` (a resolved name) whose session the user terminated.
    fn terminated_keys(&self, project: &str) -> HashSet<String>;

    /// `project`'s session rows, read from its task DB `local` and reconciled with live
    /// state, each stamped with `project`. Only called when the DB opened. A host with no
    /// session layer yet returns none, which reads as every lane offline.
    fn sessions(
        &self,
        local: &LocalStore,
        project: &str,
        config: &ProjectConfig,
    ) -> Result<Vec<WorktreeSession>, String>;

    /// `project`'s session rows when its task DB doesn't exist yet: lanes the source
    /// knows are running without any hook row. Never called for a DB that exists but
    /// can't be read. None by default.
    fn sessions_without_db(&self, _project: &str, _config: &ProjectConfig) -> Vec<WorktreeSession> {
        Vec::new()
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::collections::HashSet;
    use std::sync::Mutex;

    use keitora_tasks::{LocalStore, ProjectConfig, WorktreeSession};

    use super::SessionSource;

    /// A [`SessionSource`] with set terminate flags and rows, counting row reads.
    #[derive(Default)]
    pub struct FakeSessions {
        terminated: Mutex<HashSet<(String, String)>>,
        rows: Mutex<Vec<WorktreeSession>>,
        reads: Mutex<usize>,
        no_db_rows: Mutex<Vec<WorktreeSession>>,
    }

    impl FakeSessions {
        pub fn terminate(&self, project: &str, worktree: &str) {
            self.terminated
                .lock()
                .unwrap()
                .insert((project.into(), worktree.into()));
        }

        pub fn set_rows(&self, rows: Vec<WorktreeSession>) {
            *self.rows.lock().unwrap() = rows;
        }

        pub fn session_reads(&self) -> usize {
            *self.reads.lock().unwrap()
        }

        /// The rows a project with no task DB reads.
        pub fn set_no_db_rows(&self, rows: Vec<WorktreeSession>) {
            *self.no_db_rows.lock().unwrap() = rows;
        }

        pub fn row(project: &str, worktree: &str, state: &str) -> WorktreeSession {
            serde_json::from_value(serde_json::json!({
                "project": project,
                "worktree": worktree,
                "state": state,
                "current_task_id": null,
                "pid": null,
                "last_heartbeat": "",
            }))
            .unwrap()
        }
    }

    impl SessionSource for FakeSessions {
        fn terminated_keys(&self, project: &str) -> HashSet<String> {
            self.terminated
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p == project)
                .map(|(_, w)| w.clone())
                .collect()
        }

        fn sessions(
            &self,
            local: &LocalStore,
            _project: &str,
            _config: &ProjectConfig,
        ) -> Result<Vec<WorktreeSession>, String> {
            *self.reads.lock().unwrap() += 1;
            // Read the DB like the real reconciler does, so an unreadable one fails here.
            local.sessions_list().map_err(|e| e.to_string())?;
            Ok(self.rows.lock().unwrap().clone())
        }

        fn sessions_without_db(
            &self,
            _project: &str,
            _config: &ProjectConfig,
        ) -> Vec<WorktreeSession> {
            self.no_db_rows.lock().unwrap().clone()
        }
    }
}
