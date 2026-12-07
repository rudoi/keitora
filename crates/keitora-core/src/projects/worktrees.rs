//! A project's worktrees: the views the rail lists, and the reads and writes that change
//! which worktrees a project has.

use keitora_tasks::{ProjectConfig, ResolvedWorktree};
use serde::Serialize;

use super::SessionSource;

/// A configured worktree as the rail sees it: the resolved worktree plus whether
/// the user terminated its session.
#[derive(Serialize, Debug, Clone)]
pub struct WorktreeView {
    #[serde(flatten)]
    pub inner: ResolvedWorktree,
    /// The session stays down (no auto-spawn, no resume) until launched.
    pub terminated: bool,
}

/// The active project's worktrees, tagged with the project they were resolved for.
/// The tag lets the UI refuse a list that doesn't belong to the project it thinks is
/// active (a stale response, or the registry's active project changed underneath
/// it) instead of filing it under the wrong rail group.
#[derive(Serialize, Debug, Clone, Default)]
pub struct ProjectWorktrees {
    /// The resolved `[project].name` (what the UI's `project.name` holds); `None` with
    /// no active project.
    pub project: Option<String>,
    pub worktrees: Vec<WorktreeView>,
}

/// The active project `active`'s configured worktrees (`None`: no active project yet, an
/// empty rail), each resolved to a path and classified against the registry `user` (its
/// `default_cli`). The tag and the list come from the same resolution, so they can't
/// disagree.
pub fn worktrees_in_with(
    sessions: &dyn SessionSource,
    user: &keitora_tasks::UserConfig,
    active: Option<ProjectConfig>,
) -> Result<ProjectWorktrees, String> {
    let Some(pc) = active else {
        return Ok(ProjectWorktrees::default());
    };
    let project = pc.project.name.clone();
    let resolved = keitora_tasks::Config::from_project(pc)
        .resolved_worktrees_with(user)
        .map_err(|e| e.to_string())?;
    let worktrees = worktree_views(sessions, &project, resolved);
    Ok(ProjectWorktrees {
        project: Some(project),
        worktrees,
    })
}

/// Resolved worktrees for `project` (resolved name) with the terminated flag attached.
pub fn worktree_views(
    sessions: &dyn SessionSource,
    project: &str,
    resolved: Vec<ResolvedWorktree>,
) -> Vec<WorktreeView> {
    let terminated = sessions.terminated_keys(project);
    resolved
        .into_iter()
        .map(|inner| WorktreeView {
            terminated: terminated.contains(&inner.name),
            inner,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::test_support::FakeSessions;
    use keitora_tasks::{ProjectRef, WorktreeEntry};

    fn entry(name: &str, path: &std::path::Path) -> WorktreeEntry {
        WorktreeEntry {
            name: name.into(),
            path: Some(path.to_path_buf()),
            cli: None,
            codex_thread_id: None,
            claude_session_id: None,
            antigravity_conversation_id: None,
            diff_base: None,
        }
    }

    #[test]
    fn worktrees_carry_the_terminated_flag() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("proj-dir");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("keitora.toml"),
            "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"tasks.db\"\nworktrees = []\n",
        )
        .unwrap();
        let mut pref = ProjectRef::new(dir);
        pref.worktrees = Some(
            ["alpha", "beta"]
                .iter()
                .map(|w| entry(w, &tmp.path().join(w)))
                .collect(),
        );
        let pc = keitora_tasks::effective_config(&pref, &roots).unwrap();

        let sessions = FakeSessions::default();
        sessions.terminate("proj", "alpha");
        // The same worktree name in another project is not this one.
        sessions.terminate("other", "beta");
        let views =
            worktrees_in_with(&sessions, &keitora_tasks::UserConfig::default(), Some(pc)).unwrap();
        let tagged = serde_json::to_value(&views).unwrap();
        // The list is tagged with the resolved project it was read for.
        assert_eq!(tagged["project"], "proj");
        let json = &tagged["worktrees"];
        let flags: Vec<(String, bool)> = json
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["name"].as_str().unwrap().to_string(),
                    v["terminated"].as_bool().unwrap(),
                )
            })
            .collect();
        assert!(flags.contains(&("alpha".to_string(), true)), "{flags:?}");
        assert!(flags.contains(&("beta".to_string(), false)), "{flags:?}");
        // The resolved worktree's own fields stay flat beside the flag.
        assert!(json[0].get("path").is_some() && json[0].get("status").is_some());
    }

    #[test]
    fn worktrees_without_an_active_project_are_empty() {
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let sessions = FakeSessions::default();
        sessions.terminate("proj", "alpha");
        let views =
            worktrees_in_with(&sessions, &keitora_tasks::UserConfig::default(), None).unwrap();
        assert!(views.worktrees.is_empty());
        assert_eq!(views.project, None);
        let json = serde_json::to_value(&views).unwrap();
        assert!(json["project"].is_null());
    }

    #[test]
    fn worktrees_resolve_their_cli_against_the_given_registry() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("proj");
        std::fs::create_dir_all(&dir).unwrap();
        let pc = keitora_tasks::effective_config(&ProjectRef::new(dir), &roots).unwrap();
        for cli in [
            keitora_tasks::CliKind::Codex,
            keitora_tasks::CliKind::Claude,
        ] {
            let user = keitora_tasks::UserConfig {
                default_cli: Some(cli),
                ..Default::default()
            };
            let views =
                worktrees_in_with(&FakeSessions::default(), &user, Some(pc.clone())).unwrap();
            assert_eq!(views.worktrees[0].inner.cli, cli);
        }
    }
}
