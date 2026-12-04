//! A project's worktrees: the views the rail lists, and the reads and writes that change
//! which worktrees a project has.

use keitora_tasks::{ProjectConfig, ResolvedWorktree, WorktreeCandidate, WorktreeEntry};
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

/// The active project's configured worktrees, each resolved to a path and classified.
///
/// Tolerates the "no active project yet" state: registry-first resolution that fails
/// (e.g. `NeedsOnboarding`) yields an empty list rather than an error, so the rail
/// renders empty until onboarding completes.
pub fn worktrees(sessions: &dyn SessionSource) -> Result<ProjectWorktrees, String> {
    worktrees_in(sessions, keitora_tasks::resolve_active().ok())
}

/// [`worktrees`] for the active project `active` (`None`: no active project yet, an
/// empty rail). The tag and the list come from the same resolution, so they can't
/// disagree.
pub fn worktrees_in(
    sessions: &dyn SessionSource,
    active: Option<ProjectConfig>,
) -> Result<ProjectWorktrees, String> {
    // The process registry supplies the `default_cli` fallback (an unreadable one reads
    // as empty).
    let user = keitora_tasks::UserConfig::load().unwrap_or_default();
    worktrees_in_with(sessions, &user, active)
}

/// [`worktrees_in`] resolving against the given registry `user` (its `default_cli`), for
/// a host that keeps its own registry instead of the process one.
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

/// The git worktrees under `project_root` (via `git worktree list`) for the onboarding
/// multiselect. `already_tracked` on each reflects the project's effective worktree
/// list, so the UI can pre-check sensibly.
pub fn discover_worktrees(project_root: &str) -> Result<Vec<WorktreeCandidate>, String> {
    let root = std::path::PathBuf::from(project_root);
    // "Already tracked" reflects the effective worktree list. Resolve via the
    // registry entry's effective_config so a FILE-LESS project (no keitora.toml) still
    // reports its registry worktrees instead of an empty list; fall back to
    // a direct load for an unregistered project that has a committed file.
    let reg = keitora_tasks::UserConfig::load().unwrap_or_default();
    let tracked = reg
        .project_ref_by_root(&root)
        .and_then(|pref| keitora_tasks::effective_config(pref).ok())
        .or_else(|| ProjectConfig::load(&root).ok())
        .map(|pc| pc.worktrees())
        .unwrap_or_default();
    keitora_tasks::discover_worktrees(&root, &tracked).map_err(|e| e.to_string())
}

/// Write `entries` (name + path) as the active project's worktree list. Returns the
/// active project's resolved name and its worktree names from before the write, so
/// the caller can act on the ones that left (see [`removed_worktrees`]).
///
/// The before-list is read under the same registry write lock as the write, so another
/// writer in this process can't make it stale. Takes that lock itself: never call it
/// while holding [`keitora_tasks::UserConfig::write_lock`].
pub fn set_worktrees(entries: &[WorktreeEntry]) -> Result<(String, Vec<String>), String> {
    let pc = keitora_tasks::resolve_active().map_err(|e| e.to_string())?;
    let registry = keitora_tasks::user_config_path().map_err(|e| e.to_string())?;
    let before = keitora_tasks::set_project_worktrees_at(&registry, &pc.root, entries)
        .map_err(|e| e.to_string())?;
    Ok((pc.project.name, before))
}

/// The names in `before` that `after` no longer lists, in `before`'s order.
pub fn removed_worktrees(before: &[String], after: &[WorktreeEntry]) -> Vec<String> {
    before
        .iter()
        .filter(|name| !after.iter().any(|e| &e.name == *name))
        .cloned()
        .collect()
}

/// Create a git worktree named `name` under the active project. Returns the project it
/// was created in (for the caller's hook setup) and the new worktree.
pub fn create_worktree(name: &str) -> Result<(ProjectConfig, ResolvedWorktree), String> {
    let pc = keitora_tasks::resolve_active().map_err(|e| e.to_string())?;
    let registry = keitora_tasks::user_config_path().map_err(|e| e.to_string())?;
    let wt = keitora_tasks::create_worktree(&registry, &pc, name).map_err(|e| e.to_string())?;
    Ok((pc, wt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::test_support::FakeSessions;
    use keitora_tasks::ProjectRef;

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
        let pc = keitora_tasks::effective_config(&pref).unwrap();

        let sessions = FakeSessions::default();
        sessions.terminate("proj", "alpha");
        // The same worktree name in another project is not this one.
        sessions.terminate("other", "beta");
        let views = worktrees_in(&sessions, Some(pc)).unwrap();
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
        let views = worktrees_in(&sessions, None).unwrap();
        assert!(views.worktrees.is_empty());
        assert_eq!(views.project, None);
        let json = serde_json::to_value(&views).unwrap();
        assert!(json["project"].is_null());
    }

    #[test]
    fn worktrees_resolve_their_cli_against_the_given_registry() {
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("proj");
        std::fs::create_dir_all(&dir).unwrap();
        let pc = keitora_tasks::effective_config(&ProjectRef::new(dir)).unwrap();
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

    #[test]
    fn removed_worktrees_keeps_the_before_order_and_ignores_additions() {
        let tmp = tempfile::TempDir::new().unwrap();
        let before = vec!["keep".to_string(), "gone".to_string(), "also".to_string()];
        let after = vec![entry("keep", tmp.path()), entry("new", tmp.path())];
        assert_eq!(removed_worktrees(&before, &after), ["gone", "also"]);
        assert!(removed_worktrees(&[], &after).is_empty());
        assert_eq!(removed_worktrees(&before, &[]), before);
    }
}
