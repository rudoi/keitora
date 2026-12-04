//! The Projects Surface: the registry, its worktrees and the OS hand-offs on them.

use crate::{BackendFuture, ProjectWorktrees};
use crate::{ProjectOverview, ProjectSummary, WorktreeCandidate, WorktreeEntry};

/// Registry calls (`set_active_project`, `remove_project`, `reveal_project_root`,
/// `set_worktrees`, `create_worktree`) take the registry key; the worktree hand-offs take
/// the project's resolved name.
pub trait Projects: Send + Sync {
    /// Every registered project, in display order.
    fn list_projects(&self) -> BackendFuture<Vec<ProjectSummary>>;
    /// The active project, if any.
    fn current_project(&self) -> BackendFuture<Option<ProjectSummary>>;
    /// Every project's worktrees, sessions and active tasks.
    fn projects_overview(&self) -> BackendFuture<Vec<ProjectOverview>>;
    /// The active project's worktrees, tagged with the project they belong to.
    fn worktrees(&self) -> BackendFuture<ProjectWorktrees>;
    /// Save a new display order (registry keys; must be a permutation of the current).
    fn reorder_projects(&self, order: &[String]) -> BackendFuture<()>;
    fn set_active_project(&self, key: &str) -> BackendFuture<()>;
    fn remove_project(&self, key: &str) -> BackendFuture<()>;
    fn reveal_project_root(&self, key: &str) -> BackendFuture<()>;
    fn open_worktree_folder(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    fn open_worktree_shell(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    /// Register the git repository at `path` and make it the active project; a registered
    /// root is just made active again. Refused when `path` is not a directory or not a git
    /// repository.
    fn onboard_project(&self, path: &str) -> BackendFuture<ProjectSummary>;
    /// A legacy `task-config.json` the user can import, if there is one.
    fn detect_legacy(&self) -> BackendFuture<Option<String>>;
    /// Import the legacy config: the project it describes, registered and active, or `None`
    /// when there was none.
    fn migrate_legacy(&self) -> BackendFuture<Option<ProjectSummary>>;
    /// The git worktrees under a project root, flagged when already tracked.
    fn discover_worktrees(&self, root: &str) -> BackendFuture<Vec<WorktreeCandidate>>;
    /// Replace project `key`'s tracked worktrees with `entries`; the sessions of worktrees
    /// that left are dropped.
    fn set_worktrees(&self, key: &str, entries: Vec<WorktreeEntry>) -> BackendFuture<()>;
    /// Create a git worktree named `name` in project `key` and track it. Returns its name.
    /// Refused for an empty or invalid name or one already configured.
    fn create_worktree(&self, key: &str, name: &str) -> BackendFuture<String>;
}
