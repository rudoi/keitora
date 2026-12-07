//! The roots every per-user path of a run resolves under, passed as a value.
//!
//! A run (the app, the CLI, a test) builds one [`PathRoots`] from its own settings and
//! hands it to project resolution; nothing in this crate looks the folders up from the
//! process environment or the OS profile.

use std::path::{Path, PathBuf};

/// The folders a run's per-user paths come from: Keitora's home (status.db, the hook log,
/// a file-less project's data), the config home (the registry's base) and the user's
/// profile (`~`). All absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathRoots {
    pub(crate) keitora_home: PathBuf,
    pub(crate) config_home: PathBuf,
    pub(crate) user_profile: PathBuf,
}

impl PathRoots {
    /// Roots from their three folders. In a guarded test build (see
    /// [`crate::live_guard`]) this aborts unless the Keitora home and the registry folder
    /// lie in the temp dir and outside every live Keitora home.
    pub fn new(keitora_home: PathBuf, config_home: PathBuf, user_profile: PathBuf) -> PathRoots {
        let roots = PathRoots {
            keitora_home,
            config_home,
            user_profile,
        };
        crate::live_guard::enforce_roots(&roots);
        roots
    }

    /// Roots laid out under one folder `root`: `root/home`, `root/config` and `root/user`
    /// (a Test home's, or a test's).
    pub fn under(root: &Path) -> PathRoots {
        PathRoots::new(root.join("home"), root.join("config"), root.join("user"))
    }

    /// Roots under one test folder `dir`: [`PathRoots::under`].
    #[cfg(any(test, feature = "test-support", feature = "live-path-guard"))]
    pub fn for_test(dir: &Path) -> PathRoots {
        PathRoots::under(dir)
    }

    /// Keitora's home: status.db, the hook log and file-less projects' data.
    pub fn keitora_home(&self) -> &Path {
        &self.keitora_home
    }

    /// The OS-config base the registry folder is under.
    pub fn config_home(&self) -> &Path {
        &self.config_home
    }

    /// The registry's folder: `<config_home>/keitora`.
    pub fn registry_dir(&self) -> PathBuf {
        self.config_home.join("keitora")
    }

    /// The registry: `<config_home>/keitora/keitora.toml`.
    pub fn registry_path(&self) -> PathBuf {
        self.registry_dir().join("keitora.toml")
    }

    /// The status database: `<keitora_home>/status.db`.
    pub fn status_db(&self) -> PathBuf {
        self.keitora_home.join("status.db")
    }

    /// The hook log's folder: `<keitora_home>/logs`.
    pub fn hook_log_dir(&self) -> PathBuf {
        self.keitora_home.join("logs")
    }

    /// The default folder of per-project sidecar databases: `<registry_dir>/sidecars`.
    pub fn sidecars_dir(&self) -> PathBuf {
        self.registry_dir().join("sidecars")
    }

    /// The user's profile: what `~` names.
    pub fn user_profile(&self) -> &Path {
        &self.user_profile
    }

    /// Expand a leading `~` in `s`. `~/.keitora` and `~/.keitora/<rest>` (the default home
    /// of a file-less project's worktrees and task DB) are under the Keitora home; `~` and
    /// `~/<rest>` are under the user profile. Anything else is returned verbatim.
    /// `PathBuf::join` does not expand `~`, so this runs before any join on such a value.
    pub fn expand_tilde(&self, s: &str) -> PathBuf {
        let sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
        if let Some(rest) = s
            .strip_prefix("~/.keitora")
            .filter(|r| r.is_empty() || r.starts_with(sep))
        {
            let rest = rest.trim_start_matches(sep);
            return if rest.is_empty() {
                self.keitora_home.clone()
            } else {
                self.keitora_home.join(rest)
            };
        }
        if s == "~" {
            return self.user_profile.clone();
        }
        if let Some(rest) = s.strip_prefix("~/") {
            return self.user_profile.join(rest);
        }
        PathBuf::from(s)
    }
}

/// [`PathRoots::for_test`] under a fresh temp folder this value owns (deleted on drop), so
/// each test resolves under its own homes. Derefs to the roots.
#[cfg(any(test, feature = "live-path-guard"))]
pub struct TempRoots {
    roots: PathRoots,
    dir: tempfile::TempDir,
}

#[cfg(any(test, feature = "live-path-guard"))]
impl TempRoots {
    /// Roots under a new temp folder.
    pub fn new() -> TempRoots {
        let dir = tempfile::TempDir::new().expect("a temp dir");
        TempRoots {
            roots: PathRoots::for_test(dir.path()),
            dir,
        }
    }

    /// The temp folder the roots are under.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }
}

#[cfg(any(test, feature = "live-path-guard"))]
impl Default for TempRoots {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(test, feature = "live-path-guard"))]
impl std::ops::Deref for TempRoots {
    type Target = PathRoots;

    fn deref(&self) -> &PathRoots {
        &self.roots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_tilde_uses_the_given_roots() {
        let tmp = tempfile::TempDir::new().unwrap();
        let a = tmp.path();
        let roots = PathRoots::new(a.join("home"), a.join("config"), a.join("user"));
        assert_eq!(
            roots.expand_tilde("~/.keitora/proj"),
            a.join("home").join("proj")
        );
        assert_eq!(roots.expand_tilde("~/.keitora"), a.join("home"));
        assert_eq!(roots.expand_tilde("~/.keitora/"), a.join("home"));
        assert_eq!(roots.expand_tilde("~/x"), a.join("user").join("x"));
        assert_eq!(roots.expand_tilde("~"), a.join("user"));
        assert_eq!(roots.expand_tilde("/abs"), PathBuf::from("/abs"));
        assert_eq!(roots.expand_tilde("rel"), PathBuf::from("rel"));
        assert_eq!(
            roots.expand_tilde("~/.keitoraX"),
            a.join("user").join(".keitoraX"),
            "only the .keitora folder itself is the Keitora home"
        );
        assert_eq!(roots.expand_tilde("~x"), PathBuf::from("~x"));
    }

    #[cfg(windows)]
    #[test]
    fn a_backslash_after_the_keitora_folder_is_a_separator_on_windows() {
        let tmp = tempfile::TempDir::new().unwrap();
        let roots = PathRoots::for_test(tmp.path());
        assert_eq!(
            roots.expand_tilde("~/.keitora\\proj"),
            tmp.path().join("home").join("proj")
        );
    }

    #[test]
    fn the_derived_paths_sit_under_their_root() {
        let tmp = tempfile::TempDir::new().unwrap();
        let roots = PathRoots::for_test(tmp.path());
        let (home, config) = (tmp.path().join("home"), tmp.path().join("config"));
        assert_eq!(roots.keitora_home(), home);
        assert_eq!(roots.config_home(), config);
        assert_eq!(roots.user_profile(), tmp.path().join("user"));
        assert_eq!(roots.registry_dir(), config.join("keitora"));
        assert_eq!(
            roots.registry_path(),
            config.join("keitora").join("keitora.toml")
        );
        assert_eq!(roots.status_db(), home.join("status.db"));
        assert_eq!(roots.hook_log_dir(), home.join("logs"));
        assert_eq!(
            roots.sidecars_dir(),
            config.join("keitora").join("sidecars")
        );
    }
}
