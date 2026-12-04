//! The keys the session and daemon namespace is joined by: one string per worktree of a
//! resolved project.

/// The activity map key for a worktree: `resolved_name/worktree`.
pub fn activity_key(resolved_name: &str, worktree: &str) -> String {
    format!("{resolved_name}/{worktree}")
}

/// The transfer map key: worktree names repeat across projects, so both are part of it.
/// `project` is the resolved name (the daemon namespace the events carry).
pub fn transfer_key(project: &str, worktree: &str) -> String {
    // The same daemon-namespace key the activity map uses.
    activity_key(project, worktree)
}
