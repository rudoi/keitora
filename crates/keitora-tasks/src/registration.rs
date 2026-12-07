//! Whether a folder can be registered under a name without taking over another project.
//!
//! Sessions, activity and the herdr namespace key on a project's resolved name, and a
//! file-less project's task DB and worktrees live under `~/.keitora/<name>`: two
//! registered projects with the same name would share all of them. So registering a
//! folder under a name some *other* folder already has is refused, except when that
//! other folder has plainly moved away. Re-registering a folder (or picking one of a
//! registered project's worktrees) finds the project it already belongs to.

use std::path::{Path, PathBuf};

use crate::config::{canonical_key, effective_config, Config, ProjectRef, UserConfig};
use crate::PathRoots;

/// What registering a folder under a name should do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Registration {
    /// Nothing is in the way: register the folder under the name.
    New,
    /// The folder is already registered (as the root or a configured worktree of the
    /// project with this registry key): use that project.
    Existing(String),
    /// The project with this key (the name, in any case) has a registered folder that is
    /// gone while its parent is still there (the repo moved): re-point that entry at the
    /// new folder. Its per-machine overrides reset.
    Moved(String),
}

/// Whether a registered project's folder is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presence {
    Present,
    /// Missing, with its parent present: moved or deleted.
    Gone,
    /// Unknowable or missing with its parent (an unplugged drive, an offline share).
    Unavailable,
}

fn presence(path: &Path) -> Presence {
    match path.try_exists() {
        Ok(true) => Presence::Present,
        Ok(false) => match path.parent().map(Path::try_exists) {
            Some(Ok(true)) => Presence::Gone,
            _ => Presence::Unavailable,
        },
        Err(_) => Presence::Unavailable,
    }
}

/// Names compare without case (`Proj` and `proj` share a folder on Windows and macOS).
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The resolved name (`[project].name`) of the project registered as `key`, or the key
/// itself when its config can't be resolved.
pub fn registered_name(user: &UserConfig, key: &str, roots: &PathRoots) -> String {
    user.projects
        .get(key)
        .and_then(|pref| effective_config(pref, roots).ok())
        .map(|pc| pc.project.name)
        .unwrap_or_else(|| key.to_string())
}

/// The canonical paths of a registered project's configured worktrees.
fn worktree_paths(user: &UserConfig, pref: &ProjectRef, roots: &PathRoots) -> Vec<PathBuf> {
    effective_config(pref, roots)
        .ok()
        .and_then(|pc| Config::from_project(pc).resolved_worktrees_with(user).ok())
        .map(|wts| wts.iter().map(|w| canonical_key(&w.path)).collect())
        .unwrap_or_default()
}

/// What registering the folder `root` under `name` should do in `user`, or why it is
/// refused. `committed` says whether the name came from the folder's `keitora.toml`
/// (it shapes the advice in the refusal). This reads every registered project's
/// folder and config (resolving `~` paths under `roots`): run it outside the registry
/// lock (see [`register_checked`]).
pub fn registration_for(
    user: &UserConfig,
    name: &str,
    root: &Path,
    committed: bool,
    roots: &PathRoots,
) -> Result<Registration, String> {
    let here = canonical_key(root);
    let keys = user.ordered_project_names();
    // The folder already belongs to a project: its root first, then a worktree.
    for key in &keys {
        if canonical_key(&user.projects[key].path) == here {
            return Ok(Registration::Existing(key.clone()));
        }
    }
    for key in &keys {
        let pref = &user.projects[key];
        if worktree_paths(user, pref, roots).contains(&here) {
            if presence(&pref.path) != Presence::Present {
                return Err(format!(
                    "This folder is a worktree of '{key}', whose folder {} is missing. Remove \
                     '{key}' or register its folder again first.",
                    pref.path.display()
                ));
            }
            return Ok(Registration::Existing(key.clone()));
        }
    }

    let mut moved = None;
    for key in &keys {
        let pref = &user.projects[key];
        let presence = presence(&pref.path);
        // A missing folder's scaffold name says nothing: compare it by key only.
        let other = match presence {
            Presence::Present => registered_name(user, key, roots),
            _ => key.clone(),
        };
        let key_collides = same_name(key, name);
        if !key_collides && !same_name(&other, name) {
            continue;
        }
        match presence {
            Presence::Gone if key_collides => moved = Some(key.clone()),
            Presence::Unavailable => {
                return Err(format!(
                    "A project registered as '{key}' is at {}, which isn't available right now \
                     (an unplugged drive or an offline share?). Remove it first to register \
                     this folder under that name.",
                    pref.path.display()
                ))
            }
            _ => {
                let fix = if committed {
                    "Change [project] name in this folder's keitora.toml, or remove the other \
                     project first."
                } else {
                    "Rename this folder, or add a keitora.toml with a different [project] name, \
                     or remove the other project first."
                };
                let what = if key_collides {
                    format!("registered as '{key}'")
                } else {
                    format!("named '{other}'")
                };
                return Err(format!(
                    "A different project {what} is already registered at {}. {fix} If this \
                     folder is a worktree of that project, open the project instead.",
                    pref.path.display()
                ));
            }
        }
    }
    Ok(moved.map_or(Registration::New, Registration::Moved))
}

/// Apply `decision` to `user`: register the folder (or re-point a moved entry), or reuse
/// the existing key. Returns the key the folder is registered under.
fn apply(user: &mut UserConfig, decision: Registration, name: &str, root: &Path) -> String {
    match decision {
        Registration::Existing(key) => key,
        Registration::Moved(key) => {
            user.register(&key, root.to_path_buf());
            key
        }
        Registration::New => {
            user.register(name, root.to_path_buf());
            name.to_string()
        }
    }
}

/// Register the folder `root` under `name` in the registry file `registry`, refusing a
/// name another folder has (see [`registration_for`]), then run `finish` on the
/// registry with the folder's key; the registry is saved only when both succeed.
///
/// The check reads every registered project, so it runs on a snapshot *before* the
/// registry lock is taken; under the lock it is repeated only if the registered projects
/// changed meanwhile. Takes the lock: never call it while holding
/// [`UserConfig::write_lock`].
pub fn register_checked<T>(
    registry: &Path,
    name: &str,
    root: &Path,
    committed: bool,
    roots: &PathRoots,
    finish: impl FnOnce(&mut UserConfig, &str) -> Result<T, String>,
) -> Result<T, String> {
    let snapshot = UserConfig::load_from(registry).map_err(|e| e.to_string())?;
    let decided = registration_for(&snapshot, name, root, committed, roots)?;
    let projects = |u: &UserConfig| serde_json::to_value(&u.projects).ok();
    let before = projects(&snapshot);
    UserConfig::try_update_at(registry, |user| {
        let decision = if before.is_some() && projects(user) == before {
            decided
        } else {
            registration_for(user, name, root, committed, roots)?
        };
        let key = apply(user, decision, name, root);
        finish(user, &key)
    })
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::WorktreeEntry;
    use tempfile::TempDir;

    fn dir(base: &Path, name: &str) -> PathBuf {
        let p = base.join(name);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn committed(root: &Path, name: &str) {
        std::fs::write(
            root.join("keitora.toml"),
            format!("[project]\nname = \"{name}\"\n\n[tasks]\ndb_path = \"tasks.db\"\n"),
        )
        .unwrap();
    }

    fn registry(entries: &[(&str, &Path)]) -> UserConfig {
        let mut user = UserConfig::default();
        for (key, path) in entries {
            user.register(key, path.to_path_buf());
        }
        user
    }

    #[test]
    fn a_new_name_in_a_new_folder_is_new() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let a = dir(tmp.path(), "a");
        let b = dir(tmp.path(), "b");
        let user = registry(&[("a", &a)]);
        assert_eq!(
            registration_for(&user, "b", &b, false, &roots),
            Ok(Registration::New)
        );
    }

    #[test]
    fn the_same_key_at_another_existing_folder_is_refused() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let first = dir(&dir(tmp.path(), "repos"), "proj");
        let clone = dir(&dir(tmp.path(), "scratch"), "proj");
        let user = registry(&[("proj", &first)]);
        let err = registration_for(&user, "proj", &clone, false, &roots).unwrap_err();
        assert!(err.contains("already registered"), "{err}");
        assert!(
            err.contains("Rename this folder"),
            "file-less advice: {err}"
        );
        let err = registration_for(&user, "proj", &clone, true, &roots).unwrap_err();
        assert!(
            err.contains("[project] name in this folder's keitora.toml"),
            "{err}"
        );
    }

    #[test]
    fn the_same_resolved_name_under_another_key_is_refused() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let first = dir(tmp.path(), "first-dir");
        committed(&first, "proj");
        let other = dir(tmp.path(), "other-dir");
        let user = registry(&[("alpha", &first)]);
        let err = registration_for(&user, "proj", &other, true, &roots).unwrap_err();
        assert!(err.contains("named 'proj'"), "{err}");
    }

    #[test]
    fn names_compare_without_case() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let first = dir(tmp.path(), "one");
        let other = dir(tmp.path(), "two");
        let user = registry(&[("Proj", &first)]);
        assert!(registration_for(&user, "proj", &other, false, &roots).is_err());
    }

    #[test]
    fn a_registered_folder_comes_back_as_its_own_key() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = dir(tmp.path(), "proj");
        let user = registry(&[("my-key", &root)]);
        // Any name, any typed form of the same folder.
        let typed = root.join(".").join("..").join("proj");
        assert_eq!(
            registration_for(&user, "proj", &typed, false, &roots),
            Ok(Registration::Existing("my-key".into()))
        );
    }

    #[test]
    fn a_configured_worktree_folder_comes_back_as_its_project() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let root = dir(tmp.path(), "proj");
        let wt = dir(tmp.path(), "proj-alpha");
        let mut user = registry(&[("proj", &root)]);
        user.projects.get_mut("proj").unwrap().worktrees = Some(vec![
            WorktreeEntry::name_only("proj"),
            WorktreeEntry::new("alpha", wt.to_string_lossy().as_ref()),
        ]);
        assert_eq!(
            registration_for(&user, "proj-alpha", &wt, false, &roots),
            Ok(Registration::Existing("proj".into()))
        );
    }

    #[test]
    fn a_moved_repo_is_re_pointed_under_its_key_only() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let repos = dir(tmp.path(), "repos");
        let gone = repos.join("proj"); // parent exists, folder doesn't
        let new_home = dir(tmp.path(), "proj");
        let user = registry(&[("proj", &gone)]);
        assert_eq!(
            registration_for(&user, "proj", &new_home, false, &roots),
            Ok(Registration::Moved("proj".into()))
        );
        // Under another key the missing folder is compared by key only: no collision.
        let user = registry(&[("old", &gone)]);
        assert_eq!(
            registration_for(&user, "proj", &new_home, false, &roots),
            Ok(Registration::New)
        );
    }

    #[test]
    fn an_unavailable_folder_is_refused_not_re_pointed() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        // Neither the folder nor its parent exists: an unplugged drive, say.
        let offline = tmp.path().join("drive").join("repos").join("proj");
        let here = dir(tmp.path(), "proj");
        let user = registry(&[("proj", &offline)]);
        let err = registration_for(&user, "proj", &here, false, &roots).unwrap_err();
        assert!(err.contains("isn't available"), "{err}");
    }

    #[test]
    fn a_moved_repo_keeps_its_key_whatever_the_case() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let gone = dir(tmp.path(), "repos").join("Proj");
        let user = registry(&[("Proj", &gone)]);
        assert_eq!(
            registration_for(&user, "proj", &dir(tmp.path(), "proj"), false, &roots),
            Ok(Registration::Moved("Proj".into()))
        );
    }

    #[test]
    fn a_worktree_of_a_project_whose_folder_is_missing_is_refused() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let gone = dir(tmp.path(), "repos").join("proj");
        let wt = dir(tmp.path(), "proj-alpha");
        let mut user = registry(&[("proj", &gone)]);
        user.projects.get_mut("proj").unwrap().worktrees = Some(vec![
            WorktreeEntry::name_only("proj"),
            WorktreeEntry::new("alpha", wt.to_string_lossy().as_ref()),
        ]);
        let err = registration_for(&user, "proj-alpha", &wt, false, &roots).unwrap_err();
        assert!(err.contains("worktree of 'proj'"), "{err}");
    }

    #[test]
    fn the_refusal_names_what_collided() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let a = dir(tmp.path(), "a");
        committed(&a, "bar");
        let user = registry(&[("foo", &a)]);
        let by_key =
            registration_for(&user, "foo", &dir(tmp.path(), "foo"), false, &roots).unwrap_err();
        assert!(by_key.contains("registered as 'foo'"), "{by_key}");
        let by_name =
            registration_for(&user, "bar", &dir(tmp.path(), "bar"), false, &roots).unwrap_err();
        assert!(by_name.contains("named 'bar'"), "{by_name}");
    }

    #[test]
    fn register_checked_saves_only_when_the_check_and_the_finish_succeed() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config").join("keitora.toml");
        let first = dir(tmp.path(), "first");
        registry(&[("proj", &first)]).save_to(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        let clone = dir(&dir(tmp.path(), "other"), "proj");
        let refused = register_checked(&path, "proj", &clone, false, &roots, |_, _| Ok(()));
        assert!(refused.is_err());
        let failed = register_checked(
            &path,
            "new",
            &dir(tmp.path(), "new"),
            false,
            &roots,
            |_, _| Err::<(), _>("finish failed".to_string()),
        );
        assert_eq!(failed, Err("finish failed".to_string()));
        assert_eq!(std::fs::read(&path).unwrap(), before, "nothing was saved");
        let key = register_checked(
            &path,
            "new",
            &tmp.path().join("new"),
            false,
            &roots,
            |u, key| {
                u.set_active(key);
                Ok(key.to_string())
            },
        )
        .unwrap();
        assert_eq!(key, "new");
        let saved = UserConfig::load_from(&path).unwrap();
        assert_eq!(saved.active.as_deref(), Some("new"));
    }

    #[test]
    fn an_unresolvable_project_is_compared_by_its_key() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let broken = dir(tmp.path(), "broken-dir");
        std::fs::write(broken.join("keitora.toml"), "not = [valid toml").unwrap();
        let user = registry(&[("proj", &broken)]);
        assert_eq!(registered_name(&user, "proj", &roots), "proj");
        assert!(registration_for(&user, "proj", &dir(tmp.path(), "x"), false, &roots).is_err());
    }
}
