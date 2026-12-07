//! A Test home: a throwaway Keitora home a test or a manual check runs on, laid out as
//!
//! ```text
//! <root>/
//!   keitora-test-home.toml      the marker, written last
//!   .gitconfig                  an empty global git config
//!   home/                       KEITORA_HOME; home/<key>/tasks.db
//!   config/keitora/keitora.toml the registry under KEITORA_CONFIG_HOME
//!   data/                       the app data folder (data/transfer inside)
//!   user/                       the profile: user/.claude, user/.codex, user/AppData/{Roaming,Local}
//!   bin/                        the fake agents; the only place agents are found
//!   herdr/                      the herdr server's home
//!   tmp/                        TEMP/TMP
//!   ubt/Log.txt                 the UBT log its builds would write
//!   repos/<key>/                a git repo with a committed keitora.toml
//!   repos/<key>-wt/<name>/      its other worktrees
//! ```
//!
//! Paths in each repo's `keitora.toml` are relative to it, but the registry names each repo
//! by its absolute path, so a moved Test home fails its rails: rebuild it instead.

use std::ops::Deref;
use std::path::{Path, PathBuf};

use keitora_surfaces::World;
use keitora_tasks::path_key::{canonical, plain};
use keitora_tasks::UserConfig;

use crate::layout::MARKER;
use crate::rails::{check_root, registry_problems, LiveHomes};
use crate::seed::io;

/// A Test home at its root (canonical, without a verbatim prefix).
#[derive(Clone, Debug)]
pub struct TestHome {
    pub(crate) root: PathBuf,
}

impl TestHome {
    /// Build a Test home for `world` at `root`, which must be missing or empty. The rails run
    /// first, so nothing is written for a root that overlaps a real home; a failed build
    /// removes the folder again; the marker is written last.
    pub fn create(root: &Path, world: &World) -> Result<TestHome, String> {
        TestHome::create_in(root, world, &LiveHomes::from_env())
    }

    pub(crate) fn create_in(
        root: &Path,
        world: &World,
        live: &LiveHomes,
    ) -> Result<TestHome, String> {
        live.check(root)?;
        check_root(root)?;
        if root.exists() && std::fs::read_dir(root).map_err(io)?.next().is_some() {
            return Err(format!("{} exists and is not empty", root.display()));
        }
        // The folder was missing or empty: a failed build leaves nothing behind.
        TestHome::build(root, world).inspect_err(|_| {
            let _ = std::fs::remove_dir_all(root);
        })
    }

    /// The layout, an empty registry and the marker: what [`TestHome::create`] builds for a
    /// world with no projects.
    pub fn bare(root: &Path) -> Result<TestHome, String> {
        TestHome::create(root, &empty_world())
    }

    /// Open the Test home at `root`: it must hold the marker, stay clear of every real home,
    /// and its registry must not reach outside it.
    pub fn open(root: &Path) -> Result<TestHome, String> {
        TestHome::open_in(root, &LiveHomes::from_env())
    }

    pub(crate) fn open_in(root: &Path, live: &LiveHomes) -> Result<TestHome, String> {
        let th = TestHome {
            root: guard(root, live, "build one with scripts/test-home.ps1")?,
        };
        th.check_registry()?;
        Ok(th)
    }

    /// Delete the Test home at `root`. Refused unless it holds the marker and stays clear of
    /// every real home. Junctions inside are removed, not followed.
    pub fn reset(root: &Path) -> Result<(), String> {
        TestHome::reset_in(root, &LiveHomes::from_env())
    }

    pub(crate) fn reset_in(root: &Path, live: &LiveHomes) -> Result<(), String> {
        guard(root, live, "not deleting it")?;
        std::fs::remove_dir_all(root).map_err(io)
    }

    /// A Test home for `world` in a new temp folder (`<tempdir>/th`), removed when the
    /// result drops: the one-line entry point for in-process tests. Panics when it can't be
    /// built.
    pub fn temp(world: &World) -> TempHome {
        let dir = tempfile::TempDir::new().expect("a temp folder for a Test home");
        let home = TestHome::create(&dir.path().join("th"), world)
            .unwrap_or_else(|e| panic!("building a Test home: {e}"));
        TempHome { _dir: dir, home }
    }

    /// The rails again, as they run before settings or an environment are handed out: the
    /// marker, no real home overlapped, and a registry that stays inside.
    pub(crate) fn recheck(&self, live: &LiveHomes) -> Result<(), String> {
        guard(&self.root, live, "build one with scripts/test-home.ps1")?;
        self.check_registry()
    }

    fn check_registry(&self) -> Result<(), String> {
        let registry = UserConfig::load_from(&self.registry()).map_err(|e| e.to_string())?;
        let problems = registry_problems(&self.root, &registry);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "the Test home registry reaches outside {}: {}",
                self.root.display(),
                problems.join("; ")
            ))
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `KEITORA_HOME`: status.db, the hook log and each project's task DB.
    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// `KEITORA_CONFIG_HOME`.
    pub fn config_home(&self) -> PathBuf {
        self.root.join("config")
    }

    /// The roots a run in this Test home resolves its projects under: its Keitora home,
    /// config home and profile.
    pub fn path_roots(&self) -> keitora_tasks::PathRoots {
        keitora_tasks::PathRoots::under(&self.root)
    }

    /// The project registry.
    pub fn registry(&self) -> PathBuf {
        self.config_home().join("keitora").join("keitora.toml")
    }

    /// The app data folder.
    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    /// A transfer's scratch files and its handoff file.
    pub fn transfer(&self) -> PathBuf {
        self.data().join("transfer")
    }

    /// The profile root the run's tools see: never the user's own.
    pub fn user(&self) -> PathBuf {
        self.root.join("user")
    }

    /// Codex's home under the profile.
    pub fn codex_home(&self) -> PathBuf {
        self.user().join(".codex")
    }

    /// Claude's config folder under the profile.
    pub fn claude_config(&self) -> PathBuf {
        self.user().join(".claude")
    }

    /// The fake agents and the `keitora` CLI; first on `PATH`, and the only place agents are
    /// found.
    pub fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    /// The herdr server's home.
    pub fn herdr_home(&self) -> PathBuf {
        self.root.join("herdr")
    }

    /// `TEMP`/`TMP` of everything run on the Test home.
    pub fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// The Unreal Build Tool log the Test home's builds would write.
    pub fn ubt_log(&self) -> PathBuf {
        self.root.join("ubt").join("Log.txt")
    }

    /// The task DB of the project registered as `key`.
    pub fn task_db(&self, key: &str) -> PathBuf {
        self.home().join(key).join("tasks.db")
    }
}

/// A [`TestHome`] in a temp folder, removed when this drops.
#[derive(Debug)]
pub struct TempHome {
    _dir: tempfile::TempDir,
    home: TestHome,
}

impl Deref for TempHome {
    type Target = TestHome;

    fn deref(&self) -> &TestHome {
        &self.home
    }
}

/// A world with no projects, sessions, tasks or drives.
fn empty_world() -> World {
    World {
        projects: Vec::new(),
        active: None,
        sessions: Vec::new(),
        workflows: Vec::new(),
        server: false,
        tasks: Vec::new(),
        deps: Vec::new(),
        drives: Vec::new(),
    }
}

/// `root` as a canonical Test home root: it must hold the marker (else the error ends with
/// `or_else`) and stay clear of every live home.
fn guard(root: &Path, live: &LiveHomes, or_else: &str) -> Result<PathBuf, String> {
    if !root.join(MARKER).is_file() {
        return Err(format!(
            "{} is not a Test home (no {MARKER}); {or_else}",
            root.display()
        ));
    }
    live.check(root)?;
    Ok(plain(&canonical(root)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_tasks::CliKind;

    fn standard(tmp: &Path) -> TestHome {
        TestHome::create(&tmp.join("th"), &World::standard()).unwrap()
    }

    /// A live home somewhere else in the temp dir: unrelated to the Test home.
    fn elsewhere(tmp: &Path) -> LiveHomes {
        LiveHomes::new(vec![tmp.join("live").join(".keitora")])
    }

    #[test]
    fn create_refuses_a_folder_that_is_not_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("busy");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("keep.txt"), "x").unwrap();
        assert!(TestHome::create(&root, &World::standard()).is_err());
        assert!(root.join("keep.txt").exists());
    }

    #[test]
    fn create_refuses_a_live_home_before_writing_anything() {
        let tmp = tempfile::TempDir::new().unwrap();
        let live = LiveHomes::new(vec![tmp.path().join("live")]);
        let root = tmp.path().join("live").join("th");
        let err = TestHome::create_in(&root, &World::standard(), &live).unwrap_err();
        assert!(err.contains("overlaps the live home"), "{err}");
        assert!(!root.exists());
        assert!(!tmp.path().join("live").exists());
    }

    #[test]
    fn a_failed_build_leaves_no_folder_behind() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("th");
        let mut world = World::standard();
        // `a..b` is no valid git branch name, so adding that worktree fails mid-build.
        world.projects[2].worktrees[1].name = "a..b".into();
        assert!(TestHome::create(&root, &world).is_err());
        assert!(!root.exists(), "the half-built folder is removed");
    }

    #[test]
    fn open_refuses_a_folder_without_the_marker() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        std::fs::remove_file(th.root().join(MARKER)).unwrap();
        let err = TestHome::open_in(th.root(), &elsewhere(tmp.path())).unwrap_err();
        assert!(err.contains("is not a Test home"), "{err}");
    }

    #[test]
    fn open_refuses_a_test_home_overlapping_a_live_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        // The Test home under a live home, a live home inside it, the same folder.
        for live in [tmp.path().to_path_buf(), th.home(), th.root().to_path_buf()] {
            let err =
                TestHome::open_in(th.root(), &LiveHomes::new(vec![live.clone()])).unwrap_err();
            assert!(
                err.contains("overlaps the live home"),
                "{}: {err}",
                live.display()
            );
        }
        TestHome::open_in(th.root(), &elsewhere(tmp.path())).unwrap();
    }

    #[test]
    fn reset_deletes_only_a_marked_test_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(TestHome::reset_in(&plain, &elsewhere(tmp.path())).is_err());
        assert!(plain.exists());
        let th = standard(tmp.path());
        let live_inside = LiveHomes::new(vec![th.home()]);
        assert!(TestHome::reset_in(th.root(), &live_inside).is_err());
        assert!(th.root().exists());
        TestHome::reset(th.root()).unwrap();
        assert!(!th.root().exists());
    }

    #[test]
    fn a_created_test_home_has_its_layout_folders() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        for dir in [
            th.home(),
            th.config_home().join("keitora"),
            th.data(),
            th.transfer(),
            th.user(),
            th.codex_home(),
            th.claude_config(),
            th.user().join("AppData").join("Roaming"),
            th.user().join("AppData").join("Local"),
            th.bin(),
            th.herdr_home(),
            th.tmp(),
            th.ubt_log().parent().unwrap().to_path_buf(),
            th.root().join("repos"),
        ] {
            assert!(dir.is_dir(), "{}", dir.display());
            assert!(dir.starts_with(th.root()), "{}", dir.display());
        }
        assert!(th.root().join(".gitconfig").is_file());
        assert!(th.root().join(MARKER).is_file());
        assert_eq!(th.transfer(), th.root().join("data").join("transfer"));
        assert!(!th.root().join("gpui-state.json").exists());
    }

    #[test]
    fn bare_makes_the_layout_and_an_empty_registry() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = TestHome::bare(&tmp.path().join("th")).unwrap();
        assert!(th.bin().is_dir() && th.herdr_home().is_dir() && th.data().is_dir());
        assert_eq!(
            std::fs::read_dir(th.root().join("repos")).unwrap().count(),
            0
        );
        let registry = UserConfig::load_from(&th.registry()).unwrap();
        assert!(registry.projects.is_empty());
        assert_eq!(registry.default_cli, Some(CliKind::Claude));
        assert_eq!(registry.active, None);
        TestHome::open(th.root()).unwrap();
    }

    #[test]
    fn temp_removes_its_folder_when_dropped() {
        let th = TestHome::temp(&World::standard());
        let root = th.root().to_path_buf();
        assert!(root.join(MARKER).is_file());
        assert!(root.ends_with("th"));
        drop(th);
        assert!(!root.exists());
        assert!(!root.parent().unwrap().exists());
    }
}
