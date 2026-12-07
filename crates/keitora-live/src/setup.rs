//! Project onboarding, legacy import and worktree setup on the real backend (the rail's Add
//! project, the worktree picker, New worktree and Import).
//!
//! Every write goes to the registry [`State::registry_for_write`] gives: the home's, once
//! this build is known to save it without dropping anything. An added project becomes the
//! active one. A legacy config in a registered project's repo is
//! offered for import. A worktree that leaves the registry closes its session, only once the
//! registry write succeeded.

use std::collections::HashSet;
use std::path::PathBuf;

use keitora_core::projects::registry;
use keitora_surfaces::{BackendError, Event};
use keitora_surfaces::{ProjectSummary, WorktreeCandidate, WorktreeEntry};
use keitora_tasks::ProjectConfig;

use crate::real::{failed, map_one, State};

/// Project `key`'s config, as this home resolves it, or `NotFound`.
fn project(s: &State, key: &str) -> Result<ProjectConfig, BackendError> {
    s.view
        .project_config(key)
        .ok_or_else(|| BackendError::NotFound(format!("project {key}")))
}

/// Register the git repository at `path` and make it the active project (a legacy config in
/// it is imported on the way), then tell the rail.
pub(crate) fn onboard(s: &State, path: &str) -> Result<ProjectSummary, BackendError> {
    let registry = s.registry_for_write()?;
    #[allow(clippy::disallowed_methods)] // through registry_for_write
    let onboarded =
        registry::onboard_at(registry, path, s.view.roots()).map_err(BackendError::Invalid)?;
    registry::emit_project_reseed(s);
    registry::emit_projects_reordered(s);
    let mut summary = onboarded.summary;
    // The rail passes it on as the registry key (to the worktree picker), and shows it as
    // the project it now looks at.
    summary.name = onboarded.name;
    summary.active = true;
    map_one(&summary).ok_or_else(|| failed("the project's summary didn't map".into()))
}

/// The first legacy `task-config.json` in a registered project's repo that has no
/// committed `keitora.toml` yet (one imported already has one).
pub(crate) fn detect_legacy(s: &State) -> Result<Option<String>, BackendError> {
    Ok(legacy(s)?.map(|p| p.to_string_lossy().into_owned()))
}

fn legacy(s: &State) -> Result<Option<PathBuf>, BackendError> {
    let user = s.load()?;
    Ok(user
        .ordered_project_names()
        .iter()
        .filter_map(|key| user.projects.get(key))
        .filter(|p| !p.path.join("keitora.toml").exists())
        .find_map(|p| registry::find_in_tree_legacy(&p.path)))
}

/// Import the legacy config [`detect_legacy`] finds: the project it describes, registered and
/// active. `None` when there is none.
pub(crate) fn migrate_legacy(s: &State) -> Result<Option<ProjectSummary>, BackendError> {
    let registry = s.registry_for_write()?;
    let Some(legacy) = legacy(s)? else {
        return Ok(None);
    };
    #[allow(clippy::disallowed_methods)] // through registry_for_write
    let (config, _) = keitora_tasks::migrate_legacy(registry, &legacy, s.view.roots())
        .map_err(|e| failed(e.to_string()))?;
    // The migration registered it; onboarding the root again (a no-op on the registry, the
    // same key) activates it and names it as the rail expects.
    onboard(s, &config.root.to_string_lossy()).map(Some)
}

/// The git worktrees under `root`, flagged when its project tracks them (the project
/// registered there, else its own committed `keitora.toml`). Read only.
pub(crate) fn discover(s: &State, root: &str) -> Result<Vec<WorktreeCandidate>, BackendError> {
    let root = PathBuf::from(root);
    let user = s.load()?;
    let registered = user
        .projects
        .iter()
        .find(|(_, p)| keitora_tasks::path_key::same_path(&p.path, &root))
        .and_then(|(key, _)| s.view.project_config(key));
    let tracked = registered
        .or_else(|| ProjectConfig::load(&root, s.view.roots()).ok())
        .map(|pc| pc.worktrees())
        .unwrap_or_default();
    let found =
        keitora_tasks::discover_worktrees(&root, &tracked).map_err(|e| failed(e.to_string()))?;
    Ok(found
        .iter()
        .map(|c| WorktreeCandidate {
            name: c.name.clone(),
            branch: c.branch.clone(),
            path: c.path.to_string_lossy().into_owned(),
            already_tracked: c.already_tracked,
        })
        .collect())
}

/// Replace project `key`'s tracked worktrees with `entries`. The sessions of the worktrees
/// that leave close once the registry no longer tracks them.
pub(crate) fn set_worktrees(
    s: &State,
    key: &str,
    entries: Vec<WorktreeEntry>,
) -> Result<(), BackendError> {
    let pc = project(s, key)?;
    let kept: HashSet<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    let removed: Vec<String> = pc
        .worktrees()
        .into_iter()
        .filter(|w| !kept.contains(w.as_str()))
        .collect();
    let registry = s.registry_for_write()?;
    let mut written = Vec::with_capacity(entries.len());
    for e in &entries {
        written.push(if e.path.is_empty() {
            keitora_tasks::WorktreeEntry::name_only(&e.name)
        } else {
            keitora_tasks::WorktreeEntry::new(&e.name, PathBuf::from(&e.path))
        });
    }
    #[allow(clippy::disallowed_methods)] // through registry_for_write, the registry alone
    keitora_tasks::set_registered_worktrees_at(registry, &pc.root, &written)
        .map_err(|e| failed(e.to_string()))?;
    // Only once they have left: a failed write keeps every session.
    if let Some(sessions) = s.sessions() {
        for wt in &removed {
            sessions.release(s, key, wt)?;
        }
    }
    registry::emit_worktrees_changed(s);
    s.send(Event::SessionsChanged);
    Ok(())
}

/// Create (or adopt) worktree `name` in project `key` and track it; gives its name.
pub(crate) fn create_worktree(s: &State, key: &str, name: &str) -> Result<String, BackendError> {
    let pc = project(s, key)?;
    let registry = s.registry_for_write()?;
    #[allow(clippy::disallowed_methods)] // through registry_for_write, the registry alone
    let made = keitora_tasks::create_registered_worktree(registry, &pc, name)
        .map_err(|e| BackendError::Invalid(e.to_string()))?;
    registry::emit_worktrees_changed(s);
    Ok(made.name)
}

#[cfg(test)]
#[path = "setup_tests.rs"]
pub(crate) mod tests;
