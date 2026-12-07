//! The registry as one home reads it, shared by the backend's reads and the settings
//! services, whole. Every registry read goes through here: the rail's and the settings'
//! with [`RegistryView::load`], the diff base's with [`RegistryView::project`]; every write
//! takes its path from [`RegistryView::for_write`].

use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Arc;

use keitora_tasks::{PathRoots, ProjectConfig, ProjectRef, UserConfig};

/// One home's registry.
#[derive(Clone)]
pub(crate) struct RegistryView {
    path: PathBuf,
    /// The roots its projects' `~` paths resolve under (the home's Keitora home, config
    /// home and user profile).
    roots: PathRoots,
    /// How many times the registry file was read, shared by clones (tests count re-reads).
    #[cfg(test)]
    reads: Arc<std::sync::atomic::AtomicUsize>,
}

/// A registry under `dir` with `proj`, registered as the `keitora` CLI registers projects: no
/// `keitora.toml` in its folder, its worktrees listed in the registry (`proj` itself,
/// `alpha`, and `extra` as given, on disk or not).
#[cfg(test)]
pub(crate) fn file_less_registry(dir: &Path, extra: &[(&str, PathBuf)]) -> PathBuf {
    use keitora_tasks::{ProjectRef, WorktreeEntry};
    let proj = dir.join("repos").join("proj");
    let alpha = dir.join("repos").join("proj-wt").join("alpha");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::create_dir_all(&alpha).unwrap();
    let mut worktrees = vec![
        WorktreeEntry::new("proj", proj.clone()),
        WorktreeEntry::new("alpha", alpha),
    ];
    worktrees.extend(extra.iter().map(|(n, p)| WorktreeEntry::new(*n, p.clone())));
    let mut pref = ProjectRef::new(proj);
    pref.worktrees = Some(worktrees);
    let mut user = UserConfig::default();
    user.projects.insert("proj".into(), pref);
    let registry = dir.join("cfg").join("keitora.toml");
    std::fs::create_dir_all(registry.parent().unwrap()).unwrap();
    #[allow(clippy::disallowed_methods)] // a test's own registry
    user.save_to(&registry).unwrap();
    registry
}

/// The roots for a home given only its registry (a test's, or one built without Run
/// settings), so its projects' `~` paths stay beside the registry and never reach the
/// user's profile. A registry laid out as [`PathRoots::under`] lays one out
/// (`<base>/config/keitora/keitora.toml`, a Test home's) gets those very roots; any other
/// at `<base>/<dir>/keitora.toml` gets `<base>/home`, `<base>/config` and `<base>/user`.
pub(crate) fn roots_beside(registry: &Path) -> PathRoots {
    fn named<'a>(p: Option<&'a Path>, name: &str) -> Option<&'a Path> {
        p.filter(|p| p.file_name() == Some(name.as_ref()))
    }
    let dir = registry.parent();
    let file = named(Some(registry), "keitora.toml");
    let config = named(
        named(file.and(dir), "keitora").and_then(Path::parent),
        "config",
    );
    match config.and_then(Path::parent) {
        Some(base) => PathRoots::under(base),
        None => PathRoots::under(dir.and_then(Path::parent).unwrap_or_else(|| Path::new("."))),
    }
}

impl RegistryView {
    /// The registry at `path`, whole, its projects resolved under `roots`.
    pub(crate) fn new(path: PathBuf, roots: PathRoots) -> RegistryView {
        RegistryView {
            path,
            roots,
            #[cfg(test)]
            reads: Arc::default(),
        }
    }

    /// The registry at `path`, its projects resolved under roots beside it
    /// ([`roots_beside`]).
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn at(path: PathBuf) -> RegistryView {
        let roots = roots_beside(&path);
        RegistryView::new(path, roots)
    }

    /// The roots its projects resolve under.
    pub(crate) fn roots(&self) -> &PathRoots {
        &self.roots
    }

    /// The registry file.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The registry, read afresh.
    pub(crate) fn load(&self) -> Result<UserConfig, String> {
        self.read()
    }

    /// `key`'s entry, read afresh: `None` when it is gone.
    pub(crate) fn project(&self, key: &str) -> Option<ProjectRef> {
        self.read().ok()?.projects.remove(key)
    }

    /// [`RegistryView::project`]'s config ([`RegistryView::resolve`]).
    pub(crate) fn project_config(&self, key: &str) -> Option<ProjectConfig> {
        self.resolve(&self.project(key)?).ok()
    }

    /// The one way the backend resolves a registered project, as the `keitora` CLI resolves
    /// it: a project registered with no `keitora.toml` of its own takes the scaffold's
    /// defaults and the registry's worktrees.
    pub(crate) fn resolve(
        &self,
        pref: &keitora_tasks::ProjectRef,
    ) -> Result<ProjectConfig, keitora_tasks::ResolveError> {
        keitora_tasks::effective_config(pref, &self.roots)
    }

    /// The registry file, read.
    fn read(&self) -> Result<UserConfig, String> {
        #[cfg(test)]
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        UserConfig::load_from(&self.path).map_err(|e| e.to_string())
    }

    /// How many times the registry file has been read through this view or its clones.
    #[cfg(test)]
    pub(crate) fn reads(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The registry, for a write, once this build is known to save it without dropping a
    /// key another build (or the `keitora` CLI) wrote; else why not.
    pub(crate) fn for_write(&self) -> Result<&Path, String> {
        keitora_tasks::registry_round_trips_at(&self.path)?;
        Ok(&self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_s_projects_resolve_a_file_less_project_with_its_registry_worktrees() {
        // Its task store resolves under the Keitora home: an isolated one.
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let registry = file_less_registry(tmp.path(), &[]);
        let view = RegistryView::at(registry);
        let config = view
            .project_config("proj")
            .expect("a file-less project resolves");
        let worktrees = config.worktrees();
        assert!(worktrees.iter().any(|w| w == "proj"), "{worktrees:?}");
        assert!(worktrees.iter().any(|w| w == "alpha"), "{worktrees:?}");
    }

    /// A view given its roots resolves a file-less project's data under that Keitora home,
    /// whatever the environment names.
    #[test]
    fn a_file_less_project_resolves_under_the_view_s_roots_not_the_environment() {
        let mut env = keitora_tasks::test_env::EnvOverride::lock();
        let elsewhere = env.temp_dir_for(keitora_tasks::KEITORA_HOME_ENV);
        env.temp_dir_for(keitora_tasks::CONFIG_HOME_ENV);
        env.temp_dir_for(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
        let tmp = tempfile::TempDir::new().unwrap();
        let registry = file_less_registry(tmp.path(), &[]);
        let roots = PathRoots::for_test(&tmp.path().join("roots"));
        let view = RegistryView::new(registry, roots.clone());
        let config = view.project_config("proj").unwrap();
        let home = roots.keitora_home().join("proj");
        assert!(
            config.tasks.db_path.starts_with(&home),
            "{}",
            config.tasks.db_path.display()
        );
        assert!(config.worktrees_root().starts_with(&home));
        assert!(!config.tasks.db_path.starts_with(&elsewhere));
    }

    #[test]
    fn roots_beside_a_registry_sit_next_to_its_folder() {
        let tmp = tempfile::TempDir::new().unwrap();
        let roots = roots_beside(&tmp.path().join("cfg").join("keitora.toml"));
        assert_eq!(roots.keitora_home(), tmp.path().join("home"));
        assert_eq!(roots.config_home(), tmp.path().join("config"));
        assert_eq!(roots.user_profile(), tmp.path().join("user"));
    }

    /// A registry where [`PathRoots::under`] puts one (a Test home's) resolves under those
    /// very roots: a file-less `~/.keitora/proj` lands where the home's own roots put it.
    #[test]
    fn roots_beside_a_test_home_s_registry_are_the_home_s_own() {
        let tmp = tempfile::TempDir::new().unwrap();
        let home = PathRoots::under(tmp.path());
        let roots = roots_beside(&home.registry_path());
        assert_eq!(roots, home);
        assert_eq!(
            roots.expand_tilde("~/.keitora/proj"),
            home.expand_tilde("~/.keitora/proj")
        );
        assert_eq!(
            roots.expand_tilde("~/.keitora/proj"),
            tmp.path().join("home").join("proj")
        );
    }

    /// A registry with `proj` (active) and `other-proj`, both projects under `root`, plus
    /// `far` outside it.
    fn registry(dir: &Path) -> (PathBuf, PathBuf) {
        let root = dir.join("sb");
        for name in ["proj", "other-proj"] {
            let repo = root.join(name);
            std::fs::create_dir_all(&repo).unwrap();
            std::fs::write(
                repo.join("keitora.toml"),
                format!(
                    "[project]\nname = \"{name}\"\nworktrees_dir = \"../{name}-wt\"\n\n\
                     [tasks]\ndb_path = \"tasks.db\"\n"
                ),
            )
            .unwrap();
        }
        let path = dir.join("keitora.toml");
        let at = |p: &str| root.join(p).to_string_lossy().replace('\\', "/");
        let far = dir.join("far").to_string_lossy().replace('\\', "/");
        std::fs::write(
            &path,
            format!(
                "active = \"proj\"\nproject_order = [\"proj\", \"other-proj\", \"far\"]\n\n\
                 [projects.proj]\npath = \"{}\"\n\n\
                 [projects.other-proj]\npath = \"{}\"\n\n\
                 [projects.far]\npath = \"{far}\"\n",
                at("proj"),
                at("other-proj"),
            ),
        )
        .unwrap();
        (path, root)
    }

    fn keys(user: &UserConfig) -> Vec<&str> {
        let mut k: Vec<&str> = user.projects.keys().map(String::as_str).collect();
        k.sort_unstable();
        k
    }

    #[test]
    fn a_view_reads_the_whole_registry_and_its_active_project() {
        let tmp = tempfile::tempdir().unwrap();
        let (path, _) = registry(tmp.path());
        let view = RegistryView::at(path.clone());
        assert_eq!(view.for_write(), Ok(path.as_path()));
        let user = view.load().unwrap();
        assert_eq!(keys(&user), ["far", "other-proj", "proj"]);
        assert_eq!(user.active.as_deref(), Some("proj"));
    }

    #[test]
    fn a_project_is_read_through_the_view() {
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let (path, _) = registry(tmp.path());
        let view = RegistryView::at(path);
        assert!(view.project("far").is_some());
        assert!(view.project("proj").is_some());
        assert!(view.project("gone").is_none());
    }
}
