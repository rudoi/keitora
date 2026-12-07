//! The live Projects Surface.

use std::sync::Arc;

use keitora_core::projects::{self, registry};
use keitora_surfaces::{
    rules, BackendError, BackendFuture, ProjectOverview, ProjectSummary, ProjectWorktrees,
    WorktreeCandidate, WorktreeEntry,
};

use crate::hooks::HookWriter;
use crate::real::{active_config, failed, map_one, map_overview, map_rows, Exec, State};
use crate::setup;
impl keitora_surfaces::Projects for Exec {
    fn list_projects(&self) -> BackendFuture<Vec<ProjectSummary>> {
        self.job(|s| {
            Ok(map_rows(projects::project_summaries(
                &s.load()?,
                s.view.roots(),
            )))
        })
    }

    fn current_project(&self) -> BackendFuture<Option<ProjectSummary>> {
        self.job(|s| {
            Ok(registry::active_summary(&s.load()?, s.view.roots()).and_then(|p| map_one(&p)))
        })
    }

    fn projects_overview(&self) -> BackendFuture<Vec<ProjectOverview>> {
        self.job(|s| {
            let user = s.load()?;
            Ok(
                projects::project_overviews(&*s.session_source(&user), &user, s.view.roots())
                    .into_iter()
                    .filter_map(map_overview)
                    .collect(),
            )
        })
    }

    fn worktrees(&self) -> BackendFuture<ProjectWorktrees> {
        self.job(|s| {
            let user = s.load()?;
            let source = s.session_source(&user);
            let views = projects::worktrees::worktrees_in_with(
                &*source,
                &user,
                active_config(&s.view, &user),
            )
            .map_err(failed)?;
            Ok(ProjectWorktrees {
                project: views.project,
                worktrees: map_rows(views.worktrees),
            })
        })
    }

    fn reorder_projects(&self, order: &[String]) -> BackendFuture<()> {
        let order = order.to_vec();
        let poller = Arc::clone(&self.poller);
        self.job(move |s| {
            let user = s.load()?;
            // The projects the rail can see (one whose config won't load isn't listed);
            // any others keep their place after these.
            let shown = projects::project_summaries(&user, s.view.roots());
            let have: Vec<String> = shown.into_iter().map(|p| p.name).collect();
            if let Some(why) = rules::reorder_refusal(&order, &have) {
                return Err(BackendError::Invalid(why));
            }
            let registry = s.registry_for_write()?;
            poller.own_write(s, || {
                #[allow(clippy::disallowed_methods)] // through registry_for_write
                registry::reorder_projects_at(registry, order).map_err(failed)
            })?;
            registry::emit_projects_reordered(s);
            Ok(())
        })
    }

    fn set_active_project(&self, key: &str) -> BackendFuture<()> {
        let key = key.to_string();
        let kick = self.hooks.as_ref().map(HookWriter::kicker);
        let poller = Arc::clone(&self.poller);
        self.job(move |s| {
            State::require(&s.load()?, &key)?;
            let registry = s.registry_for_write()?;
            poller.own_write(s, || {
                #[allow(clippy::disallowed_methods)] // through registry_for_write
                registry::set_active_at(registry, &key).map_err(failed)
            })?;
            registry::emit_project_reseed(s);
            if let Some(kick) = &kick {
                kick.kick();
            }
            Ok(())
        })
    }

    /// Removes the project from the registry, then closes its sessions; recovery resumes none
    /// of them.
    fn remove_project(&self, key: &str) -> BackendFuture<()> {
        let key = key.to_string();
        let poller = Arc::clone(&self.poller);
        self.job(move |s| {
            let user = s.load()?;
            State::require(&user, &key)?;
            if let Some(why) = rules::remove_project_refusal(&key, user.active.as_deref()) {
                return Err(BackendError::Invalid(why));
            }
            // Read before it goes: recovery names sessions by resolved name.
            let resolved = user
                .projects
                .get(&key)
                .and_then(|pref| s.project_config(pref))
                .map(|c| c.project.name);
            let registry = s.registry_for_write()?;
            poller.own_write(s, || {
                #[allow(clippy::disallowed_methods)] // through registry_for_write
                registry::remove_project_at(registry, &key, s.view.roots()).map_err(failed)
            })?;
            if let (Some(se), Some(resolved)) = (&s.sessions, &resolved) {
                se.cancel_project(resolved);
            }
            // Only once it has left: a failed write keeps every session.
            let closed = match &s.sessions {
                Some(se) => se.release_project(s, &key),
                None => Ok(()),
            };
            registry::emit_projects_reordered(s);
            // And a full refresh: the project's lanes leave the overview and the sessions.
            s.send(keitora_surfaces::Event::ProjectsChanged);
            closed
        })
    }

    fn reveal_project_root(&self, key: &str) -> BackendFuture<()> {
        let key = key.to_string();
        self.job(move |s| {
            let user = s.load()?;
            let root = State::require(&user, &key)?.path.clone();
            s.opener.open_path(&root).map_err(failed)
        })
    }

    fn open_worktree_folder(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        self.open(project, worktree, false)
    }

    fn open_worktree_shell(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        self.open(project, worktree, true)
    }

    fn onboard_project(&self, path: &str) -> BackendFuture<ProjectSummary> {
        let path = path.to_string();
        self.job(move |s| setup::onboard(s, &path))
    }

    fn detect_legacy(&self) -> BackendFuture<Option<String>> {
        self.job(setup::detect_legacy)
    }

    fn migrate_legacy(&self) -> BackendFuture<Option<ProjectSummary>> {
        self.job(setup::migrate_legacy)
    }

    fn discover_worktrees(&self, root: &str) -> BackendFuture<Vec<WorktreeCandidate>> {
        let root = root.to_string();
        self.job(move |s| setup::discover(s, &root))
    }

    fn set_worktrees(&self, key: &str, entries: Vec<WorktreeEntry>) -> BackendFuture<()> {
        let key = key.to_string();
        self.job(move |s| setup::set_worktrees(s, &key, entries))
    }

    fn create_worktree(&self, key: &str, name: &str) -> BackendFuture<String> {
        let (key, name) = (key.to_string(), name.to_string());
        self.job(move |s| setup::create_worktree(s, &key, &name))
    }
}
