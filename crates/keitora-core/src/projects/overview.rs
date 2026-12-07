//! Every registered project's rail state at once: worktrees, session rows and active
//! tasks, so lanes of non-active projects show real status.

use keitora_tasks::{ActiveTask, LocalStore, ProjectConfig, UserConfig, WorktreeSession};
use serde::Serialize;

use super::worktrees::{worktree_views, WorktreeView};
use super::SessionSource;

/// One registered project's rail state: its worktrees and reconciled session states,
/// in the same wire shapes as the worktree list and the session list.
#[derive(Serialize, Debug, Clone)]
pub struct ProjectOverview {
    /// Registry key (what setting the active project takes).
    pub key: String,
    /// Resolved `[project].name` — the namespace sessions and activity key on.
    pub resolved_name: String,
    pub worktrees: Vec<WorktreeView>,
    /// Session rows with `project` stamped to `resolved_name`.
    pub sessions: Vec<WorktreeSession>,
    /// Each worktree's active task, so every project's lanes show their task line.
    pub active_tasks: Vec<ActiveTask>,
}

/// Worktrees and session states for every project registered in `user_cfg`, in display
/// order. A project whose config or worktrees fail to resolve is skipped.
pub fn project_overviews(
    sessions: &dyn SessionSource,
    user_cfg: &UserConfig,
    roots: &keitora_tasks::PathRoots,
) -> Vec<ProjectOverview> {
    user_cfg
        .ordered_project_names()
        .into_iter()
        .filter_map(|key| {
            let pc = keitora_tasks::effective_config(&user_cfg.projects[&key], roots).ok()?;
            project_overview(sessions, user_cfg, &key, pc).ok()
        })
        .collect()
}

/// One project's [`ProjectOverview`]. Session state is read through a read-only handle
/// on the project's task DB: it never creates or initialises the file (listing a
/// project must not leave files behind) and waits only briefly on a lock. A missing DB
/// yields the source's [`SessionSource::sessions_without_db`] rows; a locked or
/// unreadable one yields no sessions or tasks rather than stalling or failing the
/// overview.
pub(crate) fn project_overview(
    sessions: &dyn SessionSource,
    user_cfg: &UserConfig,
    key: &str,
    pc: ProjectConfig,
) -> Result<ProjectOverview, String> {
    let resolved = pc.project.name.clone();
    // Only a DB that is surely absent takes the no-DB rows: one that can't be checked
    // or opened (locked mid-write) must not read as its lanes gone quiet. Checked before
    // the open, so a DB a hook creates in between is opened, not read as empty.
    let missing = matches!(pc.tasks.db_path.try_exists(), Ok(false));
    let local = LocalStore::open_read_only(&pc.tasks.db_path.to_string_lossy());
    let rows = if missing {
        sessions.sessions_without_db(&resolved, &pc)
    } else {
        local
            .as_ref()
            .map_err(|e| e.to_string())
            .and_then(|local| sessions.sessions(local, &resolved, &pc))
            .unwrap_or_default()
    };
    let active_tasks = local
        .as_ref()
        .ok()
        .and_then(|local| local.active_tasks().ok())
        .unwrap_or_default();

    // The registry is already loaded; resolve against it rather than re-reading it per
    // project.
    let worktrees = keitora_tasks::Config::from_project(pc)
        .resolved_worktrees_with(user_cfg)
        .map_err(|e| e.to_string())?;
    let worktrees = worktree_views(sessions, &resolved, worktrees);
    Ok(ProjectOverview {
        key: key.to_string(),
        resolved_name: resolved,
        worktrees,
        sessions: rows,
        active_tasks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::test_support::FakeSessions;

    /// A file-less project rooted at `<tmp>/<dir>` whose task DB lives at
    /// `<tmp>/<dir>.db` (kept inside the temp dir, never under the real home).
    fn overview_project(tmp: &std::path::Path, dir: &str) -> keitora_tasks::ProjectRef {
        let root = tmp.join(dir);
        std::fs::create_dir_all(&root).unwrap();
        let mut pref = keitora_tasks::ProjectRef::new(root);
        pref.db_path = Some(tmp.join(format!("{dir}.db")));
        pref
    }

    /// Key and resolved name are reported separately, worktrees carry the terminated
    /// flag and resolve against the given registry, and a project with no task DB
    /// yields no sessions without creating the DB file or asking for session rows.
    #[test]
    fn project_overview_without_db_lists_worktrees_and_creates_nothing() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let pref = overview_project(tmp.path(), "acme");
        let pc = keitora_tasks::effective_config(&pref, &roots).unwrap();
        let db = pc.tasks.db_path.clone();
        assert!(!db.exists());

        let sessions = FakeSessions::default();
        sessions.terminate("acme", "acme");
        // The worktrees resolve against the registry passed in (its `default_cli`),
        // not one re-read from disk.
        let user = UserConfig {
            default_cli: Some(keitora_tasks::CliKind::Codex),
            ..UserConfig::default()
        };
        let o = project_overview(&sessions, &user, "registry-key", pc).unwrap();

        assert_eq!(o.key, "registry-key");
        assert_eq!(o.resolved_name, "acme");
        assert_eq!(o.worktrees.len(), 1);
        assert_eq!(o.worktrees[0].inner.name, "acme");
        assert!(o.worktrees[0].terminated);
        assert_eq!(o.worktrees[0].inner.cli, keitora_tasks::CliKind::Codex);
        assert!(o.sessions.is_empty());
        assert_eq!(
            sessions.session_reads(),
            0,
            "no DB: rows are never asked for"
        );
        assert!(!db.exists(), "listing must not create the task DB");
    }

    /// With a DB, the source's rows are what the overview carries.
    #[test]
    fn project_overview_with_db_carries_the_sources_rows() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let pref = overview_project(tmp.path(), "acme");
        let pc = keitora_tasks::effective_config(&pref, &roots).unwrap();
        LocalStore::open(&pc.tasks.db_path.to_string_lossy()).unwrap();
        let sessions = FakeSessions::default();
        sessions.set_rows(vec![FakeSessions::row("acme", "acme", "busy")]);

        let o = project_overview(&sessions, &UserConfig::default(), "k", pc).unwrap();
        assert_eq!(sessions.session_reads(), 1);
        assert_eq!(o.sessions.len(), 1);
        assert_eq!(o.sessions[0].state, "busy");
    }

    /// A task DB that can't be read (here: not SQLite at all) costs the project its
    /// session states, not its place in the overview.
    #[test]
    fn project_overview_with_unreadable_db_keeps_worktrees_without_sessions() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let pref = overview_project(tmp.path(), "acme");
        let pc = keitora_tasks::effective_config(&pref, &roots).unwrap();
        std::fs::write(&pc.tasks.db_path, b"definitely not a sqlite database file").unwrap();

        let sessions = FakeSessions::default();
        sessions.set_rows(vec![FakeSessions::row("acme", "acme", "busy")]);
        let o = project_overview(&sessions, &UserConfig::default(), "registry-key", pc).unwrap();
        assert_eq!(o.worktrees.len(), 1);
        assert!(o.sessions.is_empty());
    }

    /// A missing DB takes the source's no-DB rows; a DB that exists, readable or not,
    /// never does, so a locked DB can't read as its running lanes gone idle.
    #[test]
    fn project_overview_uses_sessions_without_db_only_when_the_file_is_missing() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let pref = overview_project(tmp.path(), "acme");
        let pc = keitora_tasks::effective_config(&pref, &roots).unwrap();
        let db = pc.tasks.db_path.clone();
        let sessions = FakeSessions::default();
        sessions.set_rows(vec![FakeSessions::row("acme", "acme", "busy")]);
        sessions.set_no_db_rows(vec![FakeSessions::row("acme", "acme", "idle")]);
        let user = UserConfig::default();

        let o = project_overview(&sessions, &user, "k", pc.clone()).unwrap();
        assert_eq!(o.sessions.len(), 1);
        assert_eq!(o.sessions[0].state, "idle", "no DB: the no-DB rows");
        assert!(!db.exists(), "the no-DB path creates nothing");

        std::fs::write(&db, b"definitely not a sqlite database file").unwrap();
        let o = project_overview(&sessions, &user, "k", pc.clone()).unwrap();
        assert!(
            o.sessions.is_empty(),
            "an unreadable DB is not a missing one"
        );

        std::fs::remove_file(&db).unwrap();
        LocalStore::open(&db.to_string_lossy()).unwrap();
        let o = project_overview(&sessions, &user, "k", pc).unwrap();
        assert_eq!(o.sessions[0].state, "busy", "a DB: the source's rows");
    }

    /// The overview loop follows display order and skips a project whose committed
    /// config is broken instead of failing the whole list.
    #[test]
    fn project_overviews_follow_order_and_skip_broken_projects() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let broken = overview_project(tmp.path(), "broken");
        std::fs::write(broken.path.join("keitora.toml"), "not = [valid toml").unwrap();

        let mut user = UserConfig::default();
        user.projects
            .insert("alpha".into(), overview_project(tmp.path(), "alpha-dir"));
        user.projects
            .insert("beta".into(), overview_project(tmp.path(), "beta-dir"));
        user.projects.insert("bad".into(), broken);
        user.set_project_order(vec!["beta".into(), "bad".into(), "alpha".into()]);

        let all = project_overviews(&FakeSessions::default(), &user, &roots);
        let keys: Vec<(&str, &str)> = all
            .iter()
            .map(|o| (o.key.as_str(), o.resolved_name.as_str()))
            .collect();
        assert_eq!(keys, [("beta", "beta-dir"), ("alpha", "alpha-dir")]);
    }

    /// The JSON keys the model reads off an overview, with the
    /// worktree's resolved fields flat beside its flag.
    #[test]
    fn project_overview_wire_keys_are_unchanged() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let pref = overview_project(tmp.path(), "acme");
        let pc = keitora_tasks::effective_config(&pref, &roots).unwrap();
        let o =
            project_overview(&FakeSessions::default(), &UserConfig::default(), "k", pc).unwrap();
        let json = serde_json::to_value(&o).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "active_tasks",
                "key",
                "resolved_name",
                "sessions",
                "worktrees"
            ]
        );
        let wt = &json["worktrees"][0];
        for k in ["name", "path", "status", "terminated", "cli"] {
            assert!(wt.get(k).is_some(), "worktree key {k} missing: {wt}");
        }
    }
}
