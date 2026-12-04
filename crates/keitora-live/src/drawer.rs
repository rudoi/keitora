//! The settings drawer's project and user forms on the real backend: the snapshot it opens
//! on, the project and user saves, the skip-permissions switch and "Commit to project file".
//!
//! Every read goes through the home's [`RegistryView`](crate::registry_view::RegistryView)
//! and every write through [`State::registry_for_write`], once this build is known to save
//! the registry without dropping anything. The write rules themselves are the core's
//! (`keitora_core::settings`): a save changes the registry's settings, and may write the
//! project's committed `keitora.toml` (its provider paths, and "Commit to project file"),
//! always surgically.

use keitora_core::settings as rules;
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::settings::{
    ProjectSettingsSave, SettingsProject, SettingsProjectProvider, SettingsSnapshot, SettingsUser,
    SettingsUserProject, SettingsUserProvider, UserSettingsSave,
};
use keitora_surfaces::{BackendError, Event};
use keitora_surfaces::{CliKind, CLI_KINDS};
use keitora_tasks::{ProjectConfig, UserConfig};
use std::collections::BTreeMap;

use crate::diff::base_spec;
use crate::real::{failed, map_one, State};
use crate::settings::tasks_cli;

/// The registry's active project as this home shows it: its key, config and the registry.
fn active(s: &State) -> Result<(String, ProjectConfig, UserConfig), BackendError> {
    let user = s.load()?;
    let key = user
        .active_project()
        .map(|(k, _)| k.to_string())
        .ok_or_else(|| BackendError::NotFound("no active project".into()))?;
    let config = s
        .view
        .project_config(&key)
        .ok_or_else(|| BackendError::NotFound(format!("project {key} doesn't resolve")))?;
    Ok((key, config, user))
}

/// The drawer's snapshot of the active project and the user config. Each provider is
/// available when a configured path resolves or the home's discovery finds it; a CLI
/// installed since the last miss shows at once.
pub(crate) fn get(s: &State) -> Result<SettingsSnapshot, BackendError> {
    let (key, config, user) = active(s)?;
    keitora_tasks::invalidate_discovery_misses();
    let discover = s.discover();
    let available = keitora_core::providers::cli_availability_with(&user, Some(&config), |cli| {
        discover(cli).is_some()
    });
    snapshot(&key, &config, &user, &available)
}

/// The snapshot of project `key` (`config`) and `user`. `name` is the registry key the drawer
/// passes back, not the name in the project's own file.
pub(crate) fn snapshot(
    key: &str,
    config: &ProjectConfig,
    user: &UserConfig,
    available: &BTreeMap<keitora_tasks::CliKind, bool>,
) -> Result<SettingsSnapshot, BackendError> {
    let days = |n: i64| u32::try_from(n).unwrap_or(0);
    let mut project_providers = ByCli::<SettingsProjectProvider>::default();
    let mut user_providers = ByCli::<SettingsUserProvider>::default();
    let mut found = ByCli::<bool>::default();
    for cli in CLI_KINDS {
        let t = tasks_cli(cli)?;
        let p = keitora_tasks::project_provider(config, t);
        project_providers.set(
            cli,
            SettingsProjectProvider {
                path: p.path.clone(),
                autonomy: p.autonomy.unwrap_or(false),
                dispatch_steps: config.dispatch.steps_for(t).to_vec(),
            },
        );
        let u = keitora_tasks::user_provider(user, t);
        user_providers.set(
            cli,
            SettingsUserProvider {
                path: u.path.clone(),
                autonomy: u.autonomy.unwrap_or(false),
            },
        );
        found.set(cli, available.get(&t).copied().unwrap_or(false));
    }
    let active = user.active.clone();
    Ok(SettingsSnapshot {
        project: SettingsProject {
            name: key.to_string(),
            root: config.root.display().to_string(),
            db_path: config.tasks.db_path.display().to_string(),
            worktrees_dir: config.project.worktrees_dir.clone(),
            archive_days: days(config.tasks.archive_days),
            log_retention_days: days(config.tasks.log_retention_days),
            providers: project_providers,
            diff_base: config.project.diff_base.as_ref().and_then(map_one),
            worktrees: config.worktrees(),
            has_committed_file: has_committed_file(config),
        },
        user: SettingsUser {
            // In the rail's order.
            projects: user
                .ordered_project_names()
                .into_iter()
                .filter_map(|name| {
                    let r = user.projects.get(&name)?;
                    Some(SettingsUserProject {
                        root: r.path.display().to_string(),
                        active: active.as_deref() == Some(name.as_str()),
                        name,
                    })
                })
                .collect(),
            active,
            providers: user_providers,
            default_cli: user
                .default_cli
                .and_then(|c| map_one(&c))
                .unwrap_or(CliKind::Claude),
            available: found,
            auto_check_updates: user.updates.auto_check(),
            agent_update_check_hours: user.updates.agent_check_hours(),
        },
    })
}

/// A project path as the form gives it: trimmed, and `None` when empty.
fn form_path(p: &Option<String>) -> Option<String> {
    p.as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
}

/// Whether the project has a committed `keitora.toml`.
fn has_committed_file(config: &ProjectConfig) -> bool {
    config.root.join("keitora.toml").exists()
}

/// Change the registry with `f`, which may refuse. `NotFound` when `f` finds no entry to
/// change; nothing is written then.
fn change_registry<T>(
    s: &State,
    f: impl FnOnce(&mut UserConfig) -> Result<T, BackendError>,
) -> Result<T, BackendError> {
    let registry = s.registry_for_write()?;
    #[allow(clippy::disallowed_methods)] // the registry from State::registry_for_write
    UserConfig::try_update_at(registry, f).map_err(|e| failed(e.to_string()))?
}

/// Save the project form to the active project's registry entry and, when it has a committed
/// `keitora.toml`, its changed provider paths there. Once the registry is written the rail is
/// told, and the diff view too when the project's base changed, even if a provider path then
/// can't be written (that failure is still the call's answer).
pub(crate) fn save_project(s: &State, save: ProjectSettingsSave) -> Result<(), BackendError> {
    s.registry_for_write()?;
    let (key, config, _) = active(s)?;
    let mut steps = BTreeMap::new();
    let mut paths = BTreeMap::new();
    for cli in CLI_KINDS {
        let p = save.providers.get(cli);
        let tcli = tasks_cli(cli)?;
        steps.insert(tcli, p.dispatch_steps.clone());
        paths.insert(tcli, form_path(&p.path));
    }
    let base = save.diff_base.clone().map(base_spec);
    let patch = rules::project_patch(
        i64::from(save.archive_days),
        i64::from(save.log_retention_days),
        save.worktrees_dir.as_deref(),
        &steps,
        base,
    )
    .map_err(BackendError::Invalid)?;
    // The provider paths that change in a committed file (a file-less project keeps none),
    // checked before anything is written.
    let changed: Vec<_> = if has_committed_file(&config) {
        paths
            .into_iter()
            .filter(|(cli, path)| *path != keitora_tasks::project_provider(&config, *cli).path)
            .collect()
    } else {
        Vec::new()
    };
    let root = config.root.clone();
    change_registry(s, |user| {
        user.set_project_settings_by_root(&root, patch)
            .then_some(())
            .ok_or_else(|| BackendError::NotFound(format!("no registry entry for {key}")))
    })?;
    let written = changed.into_iter().try_for_each(|(cli, path)| {
        #[allow(clippy::disallowed_methods)] // a project of State::registry_for_write's home
        keitora_tasks::set_project_provider_path(&root, cli, path)
            .map_err(|e| failed(e.to_string()))
    });
    let after = s.view.project_config(&key);
    if after.as_ref().map(|c| &c.project.diff_base) != Some(&config.project.diff_base) {
        keitora_core::diff::invalidate_all_bases();
        s.send(Event::DiffBaseChanged { key: key.clone() });
    }
    tell_rail(s)?;
    written
}

/// Save the user form (each provider's path and the default CLI); the rail is told.
pub(crate) fn save_user(s: &State, save: UserSettingsSave) -> Result<(), BackendError> {
    let mut providers = BTreeMap::new();
    for cli in CLI_KINDS {
        providers.insert(tasks_cli(cli)?, save.providers.get(cli).clone());
    }
    let default_cli = tasks_cli(save.default_cli)?;
    change_registry(s, |user| {
        rules::apply_user_settings(user, &providers, default_cli);
        Ok(())
    })?;
    tell_rail(s)
}

/// Set `cli`'s user-level skip-permissions (autonomy) flag. Nothing reacts until the next
/// launch, so no event.
pub(crate) fn skip_permissions(s: &State, cli: CliKind, enabled: bool) -> Result<(), BackendError> {
    let cli = tasks_cli(cli)?;
    change_registry(s, |user| {
        rules::apply_skip_permissions(user, cli, enabled);
        Ok(())
    })
}

/// Write the active project's effective settings to its committed `keitora.toml`: surgically
/// when there is one, else a new file seeded from the scaffold (never replacing one that
/// appeared meanwhile); the rail is told.
pub(crate) fn commit(s: &State) -> Result<(), BackendError> {
    s.registry_for_write()?;
    let (_, config, _) = active(s)?;
    let writes = rules::provider_writes(&config);
    if has_committed_file(&config) {
        #[allow(clippy::disallowed_methods)] // a project of State::registry_for_write's home
        keitora_tasks::write_project_settings(
            &config.root,
            config.tasks.archive_days,
            config.tasks.log_retention_days,
            config.project.worktrees_dir.clone(),
            &writes,
        )
        .map_err(|e| failed(e.to_string()))?;
    } else {
        #[allow(clippy::disallowed_methods)] // a project of State::registry_for_write's home
        rules::commit_seed(&config)
            .write_initial_new()
            .map_err(|e| failed(e.to_string()))?;
    }
    tell_rail(s)
}

/// The rail's `ProjectChanged`, read through the home's view.
fn tell_rail(s: &State) -> Result<(), BackendError> {
    let user = s.load()?;
    s.send(crate::real::project_event(&user));
    Ok(())
}

#[cfg(test)]
#[path = "drawer_tests.rs"]
mod tests;
