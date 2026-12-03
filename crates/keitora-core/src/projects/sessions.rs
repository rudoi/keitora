//! A project's worktree sessions: the hook rows in its task DB, scoped to its configured
//! worktrees and laid under the live views of its agents when there are any.

use std::collections::{HashMap, HashSet};

use keitora_tasks::{LocalStore, ProjectConfig, StatusSession, WorktreeSession};

use super::SessionSource;

/// A project's sessions as the rail shows them, and the worktrees left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reconciled {
    /// Rows overlaid with the live views, scoped to the configured worktrees, stamped
    /// with the project.
    pub sessions: Vec<WorktreeSession>,
    /// Worktrees with a hook row that are not configured for the project (sorted). They
    /// are not shown; they are kept for the health check that reports them.
    pub unconfigured: Vec<String>,
}

/// The project's worktree sessions with `views` (the agents' live state, keyed by
/// worktree) laid over the hook rows in `local` (`keitora_tasks::overlay_sessions`):
///
/// - a view sets the state (an agent without a hook row still shows);
/// - with views, a row without one reads `offline`;
/// - with no views (no live link), the rows are reported as written, marked `stale`.
///
/// Task-state reconciliation of `current_task_id` happens inside
/// `LocalStore::sessions_list`.
pub fn reconciled_sessions_in(
    local: &LocalStore,
    views: Option<&HashMap<String, StatusSession>>,
    project: &str,
    config: &ProjectConfig,
) -> Result<Reconciled, String> {
    let rows = local.sessions_list().map_err(|e| e.to_string())?;
    // A store without drive tables (or a read error) only costs synthesized rows their
    // `driven_by`.
    let drivers: HashMap<String, String> = local
        .drives_list()
        .map(|ds| ds.into_iter().map(|d| (d.driven, d.driver)).collect())
        .unwrap_or_default();
    // `worktree_sessions` rows carry no project column and the DB keeps a row for every
    // worktree that ever ran a session; only the configured ones are shown. An empty
    // configured set doesn't restrict.
    let configured = config.worktrees();
    let mut unconfigured: Vec<String> = if configured.is_empty() {
        Vec::new()
    } else {
        rows.iter()
            .filter(|r| !configured.contains(&r.worktree))
            .map(|r| r.worktree.clone())
            .collect()
    };
    unconfigured.sort();
    unconfigured.dedup();
    let mut sessions = keitora_tasks::overlay_sessions(rows, views, &configured, &drivers);
    for s in &mut sessions {
        s.project = project.to_string();
    }
    Ok(Reconciled {
        sessions,
        unconfigured,
    })
}

/// Sessions with no live link to the agents: each project's hook rows as written, marked
/// `stale`, and no worktree marked terminated. What a host shows before it runs a
/// session layer.
pub struct HookRows;

impl SessionSource for HookRows {
    fn terminated_keys(&self, _project: &str) -> HashSet<String> {
        HashSet::new()
    }

    fn sessions(
        &self,
        local: &LocalStore,
        project: &str,
        config: &ProjectConfig,
    ) -> Result<Vec<WorktreeSession>, String> {
        Ok(reconciled_sessions_in(local, None, project, config)?.sessions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A task DB in `dir` with hook rows, and a config listing `configured`.
    fn store(
        dir: &std::path::Path,
        rows: &[(&str, &str)],
        configured: &[&str],
    ) -> (LocalStore, ProjectConfig) {
        let db = dir.join("tasks.db");
        let local = LocalStore::open(&db.to_string_lossy()).unwrap();
        for (wt, state) in rows {
            local.session_upsert(wt, state, None, None).unwrap();
        }
        let mut config = ProjectConfig::scaffold(dir);
        config.tasks.db_path = db;
        config.tasks.worktrees = configured
            .iter()
            .map(|n| keitora_tasks::WorktreeEntry::new(*n, dir.join(n)))
            .collect();
        (local, config)
    }

    fn states(r: &Reconciled) -> Vec<(String, String, String, bool)> {
        let mut v: Vec<_> = r
            .sessions
            .iter()
            .map(|s| {
                (
                    s.project.clone(),
                    s.worktree.clone(),
                    s.state.clone(),
                    s.stale,
                )
            })
            .collect();
        v.sort_by(|a, b| a.1.cmp(&b.1));
        v
    }

    #[test]
    fn without_views_the_rows_read_as_written_and_stale() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (local, config) = store(
            tmp.path(),
            &[("alpha", "busy"), ("proj", "idle")],
            &["proj", "alpha"],
        );
        let r = reconciled_sessions_in(&local, None, "proj-core", &config).unwrap();
        assert_eq!(
            states(&r),
            [
                ("proj-core".into(), "alpha".into(), "busy".into(), true),
                ("proj-core".into(), "proj".into(), "idle".into(), true),
            ]
        );
        assert!(r.unconfigured.is_empty());
    }

    #[test]
    fn with_views_a_row_without_one_reads_offline() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (local, config) = store(tmp.path(), &[("alpha", "busy")], &["alpha"]);
        let views = HashMap::new();
        let r = reconciled_sessions_in(&local, Some(&views), "proj", &config).unwrap();
        assert_eq!(
            states(&r),
            [("proj".into(), "alpha".into(), "offline".into(), false)]
        );
    }

    #[test]
    fn unconfigured_rows_are_left_out_and_listed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (local, config) = store(
            tmp.path(),
            &[("alpha", "idle"), ("gone", "busy"), ("old", "idle")],
            &["alpha"],
        );
        let r = reconciled_sessions_in(&local, None, "proj", &config).unwrap();
        assert_eq!(r.sessions.len(), 1);
        assert_eq!(r.unconfigured, ["gone", "old"]);
    }

    #[test]
    fn hook_rows_serve_the_rows_and_no_terminated_flags() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (local, config) = store(tmp.path(), &[("alpha", "waiting")], &["alpha"]);
        let rows = HookRows.sessions(&local, "proj", &config).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, "waiting");
        assert!(rows[0].stale);
        assert!(HookRows.terminated_keys("proj").is_empty());
    }
}
