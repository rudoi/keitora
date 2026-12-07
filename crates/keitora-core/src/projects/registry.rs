//! Writes to the project registry (the user config listing every registered project) and
//! the change events that tell the UI to reload.
//!
//! Every writer takes the registry file it writes (`registry`): the host passes its
//! home's registry, and tests pass a temp file.
//!
//! **Locking.** [`UserConfig::write_lock`] serializes load → change → save cycles and is
//! not reentrant. Each writer documents whether it takes it; never call one that does
//! while holding it.

use std::path::{Path, PathBuf};

use keitora_tasks::{PathRoots, ProjectConfig, UserConfig};

use super::summary::{project_summary, ProjectSummary};
use crate::EmitSink;

/// `project://changed`: everything about the active project may have changed.
pub const PROJECT_CHANGED: &str = "project://changed";
/// `worktrees://changed`: re-read the worktree list.
pub const WORKTREES_CHANGED: &str = "worktrees://changed";
/// `tasks://changed`: re-read the active project's tasks.
pub const TASKS_CHANGED: &str = "tasks://changed";
/// `sessions://changed`: re-read the session rows.
pub const SESSIONS_CHANGED: &str = "sessions://changed";
/// `projects://reordered`: only the display order changed.
pub const PROJECTS_REORDERED: &str = "projects://reordered";

/// Tell the UI that everything project-scoped may have changed.
pub fn emit_project_reseed(sink: &dyn EmitSink) {
    for event in [
        PROJECT_CHANGED,
        WORKTREES_CHANGED,
        TASKS_CHANGED,
        SESSIONS_CHANGED,
    ] {
        sink.emit(event, serde_json::Value::Null);
    }
}

/// Tell the UI that the active project's worktree list changed.
pub fn emit_worktrees_changed(sink: &dyn EmitSink) {
    sink.emit(PROJECT_CHANGED, serde_json::Value::Null);
    sink.emit(WORKTREES_CHANGED, serde_json::Value::Null);
}

/// Tell the UI that only the projects' display order changed: a dedicated event, so
/// consumers of [`PROJECT_CHANGED`] (project reload, diff refresh) are not re-run.
pub fn emit_projects_reordered(sink: &dyn EmitSink) {
    sink.emit(PROJECTS_REORDERED, serde_json::Value::Null);
}

/// Persist a new project display order to the registry at `registry`. `order` may be
/// partial (see `UserConfig::set_project_order`). Takes the write lock.
pub fn reorder_projects_at(registry: &Path, order: Vec<String>) -> Result<(), String> {
    UserConfig::update_at(registry, |user_cfg| {
        user_cfg.set_project_order(order);
        Some(())
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Make the project registered as `name` the active one in the registry at `registry`.
/// Refused when no such project is registered. Takes the write lock.
pub fn set_active_at(registry: &Path, name: &str) -> Result<(), String> {
    let switched = UserConfig::update_at(registry, |user_cfg| {
        let known = user_cfg.projects.contains_key(name);
        if known {
            user_cfg.set_active(name);
        }
        known.then_some(())
    })
    .map_err(|e| e.to_string())?;
    switched.ok_or_else(|| format!("No project named '{name}' is registered."))
}

/// A project onboarding made active.
#[derive(Clone, Debug)]
pub struct Onboarded {
    /// Its registry key.
    pub name: String,
    /// Its root folder (the registered one, when the folder picked was one of its
    /// worktrees).
    pub root: PathBuf,
    /// Its summary, named by its resolved name.
    pub summary: ProjectSummary,
}

/// Register the folder at `path` as a project in `registry` and make it active: it must
/// be a git repository; a legacy in-tree `task-config.json` is migrated (writing a
/// `keitora.toml`); otherwise no `keitora.toml` is required.
///
/// A folder already registered (as a project's root or one of its configured worktrees)
/// activates that project. A name another registered folder already has is refused
/// (see [`keitora_tasks::registration_for`]): two projects with one name would share
/// sessions, a task DB and a worktrees folder. All of it (the check, registering,
/// activating and the summary) happens under one registry write, so a refusal or a
/// failure saves nothing. The legacy migration branch registers (in `registry`) before
/// the name check runs: on that branch a colliding name is not refused yet.
///
/// Validation, migration and naming run without the registry lock (migration takes it
/// itself). The project resolves under `roots`.
pub fn onboard_at(registry: &Path, path: &str, roots: &PathRoots) -> Result<Onboarded, String> {
    onboard_with(registry, path, true, roots, |user_cfg, key| {
        registered_summary(user_cfg, key, roots)
    })
}

/// Register the git repository at `path` in `registry` as [`onboard_at`] does, but leave
/// the registry's active project as it is (another app watches it and would switch to
/// the new one), and write nothing but the registry: a folder holding an in-tree legacy
/// config, which onboarding would migrate into a `keitora.toml`, is refused. The summary
/// says whether the project is the active one.
pub fn register_at(registry: &Path, path: &str, roots: &PathRoots) -> Result<Onboarded, String> {
    onboard_with(registry, path, false, roots, |user_cfg, key| {
        let mut summary = registered_summary(user_cfg, key, roots)?;
        summary.active = user_cfg.active.as_deref() == Some(key);
        Ok(summary)
    })
}

/// [`onboard_at`] building the summary with `summarize` (a test seam: the real one only
/// fails if the folder's `keitora.toml` changes mid-onboarding).
fn onboard_with(
    registry: &Path,
    path: &str,
    activate: bool,
    roots: &PathRoots,
    summarize: impl FnOnce(&UserConfig, &str) -> Result<ProjectSummary, String>,
) -> Result<Onboarded, String> {
    let root = Path::new(path);

    // 1. Validate folder exists and is a git repository.
    if !root.is_dir() {
        return Err(format!("Path is not a directory: {path}"));
    }
    if !root.join(".git").exists() {
        return Err(format!("Path is not a git repository (no .git): {path}"));
    }

    // 2. Determine the project name. A `keitora.toml` is NOT required: a project is
    //    stored in the user registry and resolves via scaffold defaults when no
    //    committed file exists. Three cases, in order:
    //      a. committed `keitora.toml` present → use its name (committed tier wins).
    //      b. in-tree legacy `task-config.json` → migrate it (writes a `keitora.toml`,
    //         preserving worktrees/db pointer) then use the resulting name.
    //      c. neither → register file-less; the name is the root basename.
    // The folder basename — the file-less project name, and the fallback when a
    // committed file isn't where we expect. Like a committed name (which
    // `ProjectConfig::load` already maps), never the name Keitora reserves for its
    // own sessions.
    let basename = || {
        root.file_name()
            .map(|n| keitora_tasks::unreserved_project_name(&n.to_string_lossy(), root))
            .ok_or_else(|| format!("cannot derive a project name from path: {path}"))
    };
    let toml_path = root.join("keitora.toml");
    let committed = toml_path.exists();
    let project_name = if committed {
        ProjectConfig::load_raw(root)
            .map_err(|e| e.to_string())?
            .project
            .name
    } else if let Some(legacy) = find_in_tree_legacy(root) {
        if !activate {
            return Err(format!(
                "{path} holds a legacy config ({}): import it from your Keitora",
                legacy.display()
            ));
        }
        keitora_tasks::migrate_legacy(registry, &legacy, roots).map_err(|e| e.to_string())?;
        // migrate_legacy may derive a project root other than `root` for unusual
        // layouts; if the keitora.toml didn't land here, fall back to a file-less
        // registration named for the picked folder rather than erroring out.
        if root.join("keitora.toml").exists() {
            ProjectConfig::load_raw(root)
                .map_err(|e| e.to_string())?
                .project
                .name
        } else {
            basename()?
        }
    } else {
        basename()?
    };

    // 3. Check, register (or reuse), activate and summarize in one registry write; the
    //    check itself runs before the lock. (Migration already registers; the folder then
    //    comes back as its own key.)
    keitora_tasks::register_checked(
        registry,
        &project_name,
        root,
        committed,
        roots,
        |user_cfg, key| {
            if activate {
                user_cfg.set_active(key);
            }
            let summary = summarize(user_cfg, key)?;
            Ok(Onboarded {
                root: user_cfg.projects[key].path.clone(),
                name: key.to_string(),
                summary,
            })
        },
    )
}

/// The summary of the project just registered as `name` in `user_cfg`, from its effective
/// config (scaffold defaults for a file-less project, the committed file otherwise, plus
/// per-machine overrides, resolved under `roots`). Marked active, and named by its
/// resolved name.
pub fn registered_summary(
    user_cfg: &UserConfig,
    name: &str,
    roots: &PathRoots,
) -> Result<ProjectSummary, String> {
    let pref = user_cfg
        .projects
        .get(name)
        .ok_or_else(|| "project missing from registry after register".to_string())?;
    let pc = keitora_tasks::effective_config(pref, roots).map_err(|e| e.to_string())?;
    Ok(project_summary(&pc, true))
}

/// The first in-tree legacy `task-config.json` at a conventional location
/// (`<root>/keitora-worktrees/shared/` or `<root>/shared/`), if any. Used to offer
/// migration on folder-pick onboarding — migration is the one onboarding path that still
/// writes a `keitora.toml`.
pub fn find_in_tree_legacy(root: &Path) -> Option<PathBuf> {
    [
        root.join("keitora-worktrees")
            .join("shared")
            .join("task-config.json"),
        root.join("shared").join("task-config.json"),
    ]
    .into_iter()
    .find(|p| p.exists())
}

/// Remove the project registered as `name` from the registry at `registry`: reads the
/// resolved name (session keys carry it), then removes the entry (clearing `active` if it
/// pointed at it). Takes the registry write lock; an unknown key changes nothing.
pub fn remove_project_at(registry: &Path, name: &str, roots: &PathRoots) -> Result<String, String> {
    let _registry = UserConfig::write_lock();
    let resolved = UserConfig::load_from(registry)
        .map(|user| resolved_project_name(&user, name, roots))
        .unwrap_or_else(|_| name.to_string());
    keitora_tasks::remove_project_from_registry_at(registry, name).map_err(|e| e.to_string())?;
    Ok(resolved)
}

/// The registry's active project, named by its registry key (as the project list names
/// it), or `None` when no registered project is active or it can't be resolved. Only the
/// registry decides: no `$KEITORA_PROJECT`, no working-directory match.
pub fn active_summary(user: &UserConfig, roots: &PathRoots) -> Option<ProjectSummary> {
    let (key, pref) = user.active_project()?;
    let pc = keitora_tasks::effective_config(pref, roots).ok()?;
    let mut summary = project_summary(&pc, true);
    summary.name = key.to_string();
    Some(summary)
}

/// The resolved name (`[project].name`) of the project registered as `registry_name`;
/// the registry name itself when it cannot be resolved.
pub(crate) fn resolved_project_name(
    user: &UserConfig,
    registry_name: &str,
    roots: &PathRoots,
) -> String {
    keitora_tasks::registered_name(user, registry_name, roots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_tasks::ProjectRef;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    impl EmitSink for Recorder {
        fn emit(&self, event: &str, payload: serde_json::Value) {
            assert!(payload.is_null(), "project events carry no payload");
            self.0.lock().unwrap().push(event.to_string());
        }
    }

    /// A temp dir with a registry file path inside it (not created).
    fn registry(tmp: &Path) -> PathBuf {
        tmp.join("config").join("keitora").join("keitora.toml")
    }

    fn dir(tmp: &Path, name: &str) -> PathBuf {
        let p = tmp.join(name);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// A saved registry with projects `alpha` and `beta`.
    fn saved_two_projects(tmp: &Path) -> PathBuf {
        let reg = registry(tmp);
        let mut user = UserConfig::default();
        user.projects
            .insert("alpha".into(), ProjectRef::new(dir(tmp, "alpha-dir")));
        user.projects
            .insert("beta".into(), ProjectRef::new(dir(tmp, "beta-dir")));
        user.set_active("alpha");
        user.save_to(&reg).unwrap();
        reg
    }

    #[test]
    fn the_reseed_tells_every_project_scoped_reader_in_order() {
        let rec = Recorder::default();
        emit_project_reseed(&rec);
        assert_eq!(
            *rec.0.lock().unwrap(),
            [
                "project://changed",
                "worktrees://changed",
                "tasks://changed",
                "sessions://changed"
            ]
        );
        let rec = Recorder::default();
        emit_projects_reordered(&rec);
        assert_eq!(*rec.0.lock().unwrap(), ["projects://reordered"]);
        let rec = Recorder::default();
        emit_worktrees_changed(&rec);
        assert_eq!(
            *rec.0.lock().unwrap(),
            ["project://changed", "worktrees://changed"]
        );
    }

    #[test]
    fn reorder_saves_the_order_and_keeps_the_rest() {
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        reorder_projects_at(&reg, vec!["beta".into(), "alpha".into()]).unwrap();
        let user = UserConfig::load_from(&reg).unwrap();
        assert_eq!(user.ordered_project_names(), ["beta", "alpha"]);
        assert_eq!(user.active.as_deref(), Some("alpha"));
    }

    #[test]
    fn set_active_switches_a_registered_project() {
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        set_active_at(&reg, "beta").unwrap();
        assert_eq!(
            UserConfig::load_from(&reg).unwrap().active.as_deref(),
            Some("beta")
        );
    }

    #[test]
    fn set_active_refuses_an_unknown_project_and_leaves_the_file_alone() {
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        let before = std::fs::read(&reg).unwrap();
        assert_eq!(
            set_active_at(&reg, "gamma"),
            Err("No project named 'gamma' is registered.".to_string())
        );
        assert_eq!(std::fs::read(&reg).unwrap(), before);
    }

    #[test]
    fn onboarding_refuses_a_missing_folder_or_one_without_git() {
        let roots = keitora_tasks::TempRoots::new();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = registry(tmp.path());
        let missing = tmp.path().join("nope").to_string_lossy().into_owned();
        assert_eq!(
            onboard_at(&reg, &missing, &roots).unwrap_err(),
            format!("Path is not a directory: {missing}")
        );
        let plain = dir(tmp.path(), "plain").to_string_lossy().into_owned();
        assert_eq!(
            onboard_at(&reg, &plain, &roots).unwrap_err(),
            format!("Path is not a git repository (no .git): {plain}")
        );
        assert!(!reg.exists(), "a refused folder writes nothing");
    }

    #[test]
    fn onboarding_a_fileless_repo_registers_its_basename_and_activates_it() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        let repo = dir(tmp.path(), "my-game");
        dir(&repo, ".git");
        let o = onboard_at(&reg, &repo.to_string_lossy(), &roots).unwrap();
        let (name, root) = (o.name, o.root);
        let user = UserConfig::load_from(&reg).unwrap();
        assert_eq!(name, "my-game");
        assert_eq!(root, repo);
        assert_eq!(o.summary.name, "my-game");
        assert!(!repo.join("keitora.toml").exists(), "no file is written");
        let saved = UserConfig::load_from(&reg).unwrap();
        assert_eq!(saved.active.as_deref(), Some("my-game"));
        assert!(saved.projects.contains_key("alpha"), "others are kept");
        assert_eq!(saved.active, user.active);

        let summary = registered_summary(&user, &name, &roots).unwrap();
        assert_eq!(summary.name, "my-game");
        assert!(summary.active);
        assert!(registered_summary(&user, "gamma", &roots).is_err());
    }

    /// Registering leaves the registry's active project as it was, and writes only the
    /// registry.
    #[test]
    fn registering_a_repo_never_switches_the_active_project() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        let active = UserConfig::load_from(&reg).unwrap().active;
        let repo = dir(tmp.path(), "my-game");
        dir(&repo, ".git");
        let o = register_at(&reg, &repo.to_string_lossy(), &roots).unwrap();
        assert_eq!(o.name, "my-game");
        assert!(!o.summary.active);
        let saved = UserConfig::load_from(&reg).unwrap();
        assert!(saved.projects.contains_key("my-game"));
        assert_eq!(saved.active, active, "the active project is untouched");
        assert!(!repo.join("keitora.toml").exists());
    }

    /// A folder with an in-tree legacy config would be migrated into a `keitora.toml`:
    /// registering refuses it and writes nothing.
    #[test]
    fn registering_a_legacy_repo_is_refused_and_writes_nothing() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        let before = std::fs::read(&reg).unwrap();
        let repo = dir(tmp.path(), "old-game");
        dir(&repo, ".git");
        let shared = dir(&repo, "shared");
        std::fs::write(shared.join("task-config.json"), b"{}").unwrap();
        let err = register_at(&reg, &repo.to_string_lossy(), &roots).unwrap_err();
        assert!(err.contains("import it from your Keitora"), "{err}");
        assert_eq!(std::fs::read(&reg).unwrap(), before);
        assert!(!repo.join("keitora.toml").exists());
    }

    #[test]
    fn onboarding_a_repo_with_a_committed_file_uses_its_name() {
        let roots = keitora_tasks::TempRoots::new();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = registry(tmp.path());
        let repo = dir(tmp.path(), "repo-dir");
        dir(&repo, ".git");
        std::fs::write(
            repo.join("keitora.toml"),
            "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"tasks.db\"\n",
        )
        .unwrap();
        let o = onboard_at(&reg, &repo.to_string_lossy(), &roots).unwrap();
        let name = o.name;
        let user = UserConfig::load_from(&reg).unwrap();
        assert_eq!(name, "proj");
        // The summary is named by the resolved name, as onboarding always returned it.
        assert_eq!(
            registered_summary(&user, "proj", &roots).unwrap().name,
            "proj"
        );
    }

    /// A second clone whose committed name matches a registered project is refused, and
    /// the registry is left exactly as it was.
    #[test]
    fn onboarding_a_second_clone_with_the_same_name_is_refused() {
        let roots = keitora_tasks::TempRoots::new();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = registry(tmp.path());
        let first = dir(&dir(tmp.path(), "repos"), "proj");
        let clone = dir(&dir(tmp.path(), "scratch"), "proj-copy");
        for repo in [&first, &clone] {
            dir(repo, ".git");
            std::fs::write(
                repo.join("keitora.toml"),
                "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"tasks.db\"\n",
            )
            .unwrap();
        }
        onboard_at(&reg, &first.to_string_lossy(), &roots).unwrap();
        let before = std::fs::read(&reg).unwrap();
        let err = onboard_at(&reg, &clone.to_string_lossy(), &roots).unwrap_err();
        assert!(err.contains("already registered"), "{err}");
        assert_eq!(std::fs::read(&reg).unwrap(), before, "nothing was written");
    }

    /// Picking a registered folder again (or one of its worktrees) activates that project
    /// under its existing key: no second key for the same folder.
    #[test]
    fn onboarding_a_registered_folder_again_reuses_its_key() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        let alpha = tmp.path().join("alpha-dir");
        dir(&alpha, ".git");
        let o = onboard_at(&reg, &alpha.to_string_lossy(), &roots).unwrap();
        assert_eq!(o.name, "alpha");
        let saved = UserConfig::load_from(&reg).unwrap();
        assert_eq!(saved.projects.len(), 2, "no duplicate key");
        assert_eq!(saved.active.as_deref(), Some("alpha"));
    }

    /// A summary that fails after the check saves nothing: the project is neither
    /// registered nor active, so no caller is left half-switched.
    #[test]
    fn a_failed_summary_leaves_the_registry_untouched() {
        let roots = keitora_tasks::TempRoots::new();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        let before = std::fs::read(&reg).unwrap();
        let repo = dir(tmp.path(), "my-game");
        dir(&repo, ".git");
        let err = onboard_with(&reg, &repo.to_string_lossy(), true, &roots, |_, _| {
            Err("keitora.toml changed underneath".to_string())
        })
        .unwrap_err();
        assert_eq!(err, "keitora.toml changed underneath");
        assert_eq!(std::fs::read(&reg).unwrap(), before);
    }

    #[test]
    fn onboarding_a_legacy_repo_registers_it_in_the_given_registry() {
        let roots = keitora_tasks::TempRoots::new();
        let tmp = tempfile::TempDir::new().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let reg = base
            .join("user_config")
            .join("keitora")
            .join("keitora.toml");
        let repo = dir(&base, "keitora");
        // A real repository: the migration roots the project at the git top level.
        let init = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["init", "-q"])
            .status()
            .unwrap();
        assert!(init.success());
        let shared = dir(&repo, "shared");
        let db = shared.join("tasks.db");
        std::fs::write(&db, b"").unwrap();
        let json = format!(
            r#"{{"db_path": "{}", "archive_days": 30, "log_retention_days": 90, "worktrees": ["alpha"]}}"#,
            db.display().to_string().replace('\\', "\\\\")
        );
        std::fs::write(shared.join("task-config.json"), json).unwrap();

        let o = onboard_at(&reg, &repo.to_string_lossy(), &roots).unwrap();

        assert_eq!(o.name, "keitora");
        assert!(
            repo.join("keitora.toml").exists(),
            "the legacy config migrated"
        );
        let user = UserConfig::load_from(&reg).unwrap();
        assert!(
            user.projects.contains_key("keitora"),
            "the migration registered the project in the registry it was given"
        );
    }

    #[test]
    fn legacy_configs_are_found_at_either_conventional_place() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = dir(tmp.path(), "proj");
        assert_eq!(find_in_tree_legacy(&root), None);
        let shared = dir(&root, "shared").join("task-config.json");
        std::fs::write(&shared, "{}").unwrap();
        assert_eq!(find_in_tree_legacy(&root), Some(shared));
        let nested = dir(&root.join("keitora-worktrees"), "shared").join("task-config.json");
        std::fs::write(&nested, "{}").unwrap();
        assert_eq!(
            find_in_tree_legacy(&root),
            Some(nested),
            "the worktrees one wins"
        );
    }

    #[test]
    fn removing_at_a_path_drops_the_entry_clears_active_and_reports_the_resolved_name() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        assert_eq!(
            remove_project_at(&reg, "alpha", &roots).unwrap(),
            "alpha-dir"
        );
        let user = UserConfig::load_from(&reg).unwrap();
        assert!(!user.projects.contains_key("alpha"));
        assert!(user.projects.contains_key("beta"));
        assert_eq!(user.active, None, "the active project was removed");

        let before = std::fs::read(&reg).unwrap();
        assert_eq!(remove_project_at(&reg, "gamma", &roots).unwrap(), "gamma");
        assert_eq!(
            std::fs::read(&reg).unwrap(),
            before,
            "an unknown key changes nothing"
        );
    }

    #[test]
    fn the_active_summary_is_named_by_its_registry_key() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let reg = saved_two_projects(tmp.path());
        let mut user = UserConfig::load_from(&reg).unwrap();
        let s = active_summary(&user, &roots).unwrap();
        assert_eq!(
            (s.name.as_str(), s.resolved_name.as_str()),
            ("alpha", "alpha-dir")
        );
        assert!(s.active);
        user.active = None;
        assert_eq!(active_summary(&user, &roots), None);
        user.active = Some("gone".into());
        assert_eq!(
            active_summary(&user, &roots),
            None,
            "an active key with no entry"
        );
    }

    #[test]
    fn a_removed_projects_resolved_name_falls_back_to_its_key() {
        let roots = keitora_tasks::TempRoots::new();
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = dir(tmp.path(), "repo-dir");
        std::fs::write(
            repo.join("keitora.toml"),
            "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"tasks.db\"\n",
        )
        .unwrap();
        let mut user = UserConfig::default();
        user.projects.insert("key".into(), ProjectRef::new(repo));
        assert_eq!(resolved_project_name(&user, "key", &roots), "proj");
        assert_eq!(resolved_project_name(&user, "unknown", &roots), "unknown");
    }
}
