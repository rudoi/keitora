//! The Diff Surface: a worktree's changes against its diff base.

use std::sync::Arc;

use crate::diff::{DiffBase, DiffBaseInfo, DiffFileSummary, FileDiff, FileDiffQuery};
use crate::{BackendFuture, DiffWatch};

/// Keyed on the project's registry key (two registry entries can share a resolved name,
/// and these calls need the worktree's path).
pub trait Diff: Send + Sync {
    /// Every changed file against the worktree's diff base: committed, uncommitted and
    /// untracked.
    fn diff_summary(
        &self,
        key: &str,
        worktree: &str,
        ignore_ws: bool,
    ) -> BackendFuture<Vec<DiffFileSummary>>;
    /// Committed changes only, with no working-tree scan, for a fast first paint.
    fn diff_committed(
        &self,
        key: &str,
        worktree: &str,
        ignore_ws: bool,
    ) -> BackendFuture<Vec<DiffFileSummary>>;
    /// One file's structured diff with highlight spans.
    fn file_diff(
        &self,
        key: &str,
        worktree: &str,
        query: &FileDiffQuery,
    ) -> BackendFuture<Arc<FileDiff>>;
    /// A cheap token that changes when the worktree's changes may have.
    fn diff_revision(&self, key: &str, worktree: &str) -> BackendFuture<String>;
    /// The worktree's resolved diff base.
    fn diff_base(&self, key: &str, worktree: &str) -> BackendFuture<DiffBaseInfo>;
    /// Set the worktree's diff-base override, or clear it with `None` (the project default
    /// applies). Emits `Event::DiffBaseChanged`.
    fn set_diff_base(&self, key: &str, worktree: &str, base: Option<DiffBase>)
        -> BackendFuture<()>;
    /// Watch the worktree's files while the guard lives.
    fn diff_watch(&self, key: &str, worktree: &str) -> DiffWatch;
}
