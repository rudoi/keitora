//! The Demo's Projects Surface.

use keitora_surfaces::{
    BackendFuture, ProjectOverview, ProjectSummary, ProjectWorktrees, Projects, WorktreeCandidate,
    WorktreeEntry,
};

use crate::mock::{Action, Demo, State};

impl Projects for Demo {
    fn list_projects(&self) -> BackendFuture<Vec<ProjectSummary>> {
        self.read(|st| st.projects.iter().map(|p| st.summary(p)).collect())
    }

    fn current_project(&self) -> BackendFuture<Option<ProjectSummary>> {
        self.read(State::current)
    }

    fn projects_overview(&self) -> BackendFuture<Vec<ProjectOverview>> {
        self.read(|st| {
            st.projects
                .iter()
                .map(|p| ProjectOverview {
                    key: p.key.clone(),
                    resolved_name: p.resolved().to_string(),
                    worktrees: p.worktrees.clone(),
                    sessions: p.sessions.clone(),
                    active_tasks: p.active_tasks.clone(),
                })
                .collect()
        })
    }

    fn worktrees(&self) -> BackendFuture<ProjectWorktrees> {
        self.read(|st| match st.ready_project() {
            Some(p) => ProjectWorktrees {
                project: Some(p.resolved().to_string()),
                worktrees: p.worktrees.clone(),
            },
            None => ProjectWorktrees {
                project: None,
                worktrees: Vec::new(),
            },
        })
    }

    fn reorder_projects(&self, order: &[String]) -> BackendFuture<()> {
        let order = order.to_vec();
        self.act(
            Action::ReorderProjects {
                order: order.clone(),
            },
            move |st| st.reorder(order),
        )
    }

    fn set_active_project(&self, key: &str) -> BackendFuture<()> {
        let key = key.to_string();
        self.act(Action::SetActiveProject { key: key.clone() }, move |st| {
            st.set_active(key)
        })
    }

    fn remove_project(&self, key: &str) -> BackendFuture<()> {
        let key = key.to_string();
        self.act(Action::RemoveProject { key: key.clone() }, move |st| {
            st.remove(key)
        })
    }

    fn reveal_project_root(&self, key: &str) -> BackendFuture<()> {
        self.record(Action::RevealProjectRoot {
            key: key.to_string(),
        })
    }

    fn open_worktree_folder(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        self.record(Action::OpenWorktreeFolder {
            project: project.to_string(),
            worktree: worktree.to_string(),
        })
    }

    fn open_worktree_shell(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        self.record(Action::OpenWorktreeShell {
            project: project.to_string(),
            worktree: worktree.to_string(),
        })
    }

    fn onboard_project(&self, path: &str) -> BackendFuture<ProjectSummary> {
        let path = path.to_string();
        self.act(Action::OnboardProject { path: path.clone() }, move |st| {
            st.onboard(path)
        })
    }

    fn detect_legacy(&self) -> BackendFuture<Option<String>> {
        self.read(|st| st.legacy.clone())
    }

    fn migrate_legacy(&self) -> BackendFuture<Option<ProjectSummary>> {
        self.act(Action::MigrateLegacy, State::migrate)
    }

    fn discover_worktrees(&self, root: &str) -> BackendFuture<Vec<WorktreeCandidate>> {
        let root = root.to_string();
        self.act(
            Action::DiscoverWorktrees { root: root.clone() },
            move |st| st.discover(&root),
        )
    }

    fn set_worktrees(&self, key: &str, entries: Vec<WorktreeEntry>) -> BackendFuture<()> {
        let key = key.to_string();
        self.act(
            Action::SetWorktrees {
                key: key.clone(),
                entries: entries.clone(),
            },
            move |st| st.set_tracked(&key, entries),
        )
    }

    fn create_worktree(&self, key: &str, name: &str) -> BackendFuture<String> {
        let (key, name) = (key.to_string(), name.to_string());
        self.act(
            Action::CreateWorktree {
                key: key.clone(),
                name: name.clone(),
            },
            move |st| st.create(&key, &name),
        )
    }
}
